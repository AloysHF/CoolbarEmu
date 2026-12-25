//! Screen stack and DreamFactory engine services (groups 14 and 11).

use armv4t_emu::Memory;

use super::super::{
    CoolbarMachine, DREAM_FACTORY_MEMORY_BLOCK_SLOT, DREAM_FACTORY_PACKAGE_SLOT, MEMORY_BLOCK_PTR,
    METHOD_KIND_GAMEOLD, SCREEN_IS_IN_QUIT,
};

fn clip_panel_rect(memory: &mut impl Memory, rect: u32, size: (u32, u32)) {
    let (screen_width, screen_height) = (size.0 as i32, size.1 as i32);
    let mut x = memory.r16(rect) as i16 as i32;
    let mut y = memory.r16(rect.wrapping_add(2)) as i16 as i32;
    let mut width = memory.r16(rect.wrapping_add(4)) as i16 as i32;
    let mut height = memory.r16(rect.wrapping_add(6)) as i16 as i32;

    if x + width < 0 || x > screen_width || y + height < 0 || y > screen_height {
        (x, y, width, height) = (0, 0, 0, 0);
    }
    if x < 0 {
        width += x;
        x = 0;
    }
    if x + width > screen_width {
        width = screen_width - x;
    }
    if y + height > screen_height {
        height = screen_height - y;
    }

    for (offset, value) in [x, y, width, height].into_iter().enumerate() {
        memory.w16(rect.wrapping_add((offset * 2) as u32), value as i16 as u16);
    }
}

fn add_panel_dirty_rect(memory: &mut impl Memory, panel: u32, rect: u32) {
    let count = memory.r32(panel.wrapping_add(4));
    let capacity = memory.r32(panel.wrapping_add(8));
    let table = memory.r32(panel.wrapping_add(12));
    if count >= capacity || table == 0 {
        return;
    }
    let entry = memory.r32(table.wrapping_add(count.wrapping_mul(4)));
    if entry == 0 {
        return;
    }
    let mut bytes = [0; 8];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = memory.r8(rect.wrapping_add(index as u32));
    }
    for (index, byte) in bytes.into_iter().enumerate() {
        memory.w8(entry.wrapping_add(index as u32), byte);
    }
    memory.w32(panel.wrapping_add(4), count.wrapping_add(1));
}

pub(super) fn invalidate_panel(
    memory: &mut impl Memory,
    panel: u32,
    kind: i16,
    rect: u32,
    size: (u32, u32),
) {
    if panel == 0 || rect == 0 {
        return;
    }
    clip_panel_rect(memory, rect, size);
    if kind == 2 {
        let mut pending = vec![panel];
        let mut visited = std::collections::BTreeSet::new();
        while let Some(current) = pending.pop() {
            if current == 0 || !visited.insert(current) || visited.len() > 4096 {
                continue;
            }
            add_panel_dirty_rect(memory, current, rect);
            let sibling = memory.r32(current.wrapping_add(32));
            let child = memory.r32(current.wrapping_add(36));
            if sibling != 0 {
                pending.push(sibling);
            }
            if child != 0 {
                pending.push(child);
            }
        }
    } else if kind == 4 {
        add_panel_dirty_rect(memory, panel, rect);
    }
}

impl CoolbarMachine {
    pub(crate) fn handle_panel_service(&mut self, offset: u32) -> anyhow::Result<()> {
        let root = self.register(0);
        if offset == 0x38 {
            return self.handle_fixed_gameold_region_service(4);
        }
        if offset == 0x28 {
            let slot = self.register(2);
            let child = self.register(1);
            if root != 0 && child != 0 && child != root && slot <= 1 {
                let mut tail = root;
                if slot == 1 {
                    let first = self.memory.r32(root + 36);
                    if first == 0 {
                        self.memory.w32(root + 36, child);
                        self.set_result(0);
                        return Ok(());
                    }
                    tail = first;
                }
                let mut visited = std::collections::BTreeSet::new();
                while visited.insert(tail) && visited.len() <= 4096 {
                    // Scene transitions reuse their panels. Reattaching one
                    // already in this chain would give the guest a cycle.
                    if tail == child {
                        break;
                    }
                    let next = self.memory.r32(tail + 32);
                    if next == 0 {
                        self.memory.w32(tail + 32, child);
                        break;
                    }
                    tail = next;
                }
            }
        } else if offset == 0x34 {
            let mut pending = vec![root];
            let mut visited = std::collections::BTreeSet::new();
            while let Some(panel) = pending.pop() {
                if panel == 0 || !visited.insert(panel) || visited.len() > 4096 {
                    continue;
                }
                let callback = self.memory.r32(panel + 44);
                // An untouched method slot has no guest callback registered.
                if callback != 0
                    && callback != Self::method_stub_address(super::super::METHOD_KIND_PANEL, 44)
                {
                    let context = self.memory.r32(panel + 16);
                    let cpu = self.cpu;
                    let result = self.invoke_callback(
                        callback,
                        context,
                        0,
                        0,
                        crate::DEFAULT_INSTRUCTION_LIMIT,
                    );
                    self.cpu = cpu;
                    result?;
                }
                pending.push(self.memory.r32(panel + 32));
                pending.push(self.memory.r32(panel + 36));
            }
        } else if offset == 0x3c {
            let kind = self.register(1) as i16;
            let rectangle = self.register(2);
            let size = self.framebuffer_size();
            invalidate_panel(&mut self.memory, root, kind, rectangle, size);
        }
        self.set_result(0);
        Ok(())
    }

    /// Queue the outgoing screen's destroy callback (screen slot +4, pairing
    /// the initializer) so its resources are released before the incoming
    /// screen initializes. `incoming` suppresses the call when the guest
    /// re-selects the screen it is already on. No-op when the slot is unset
    /// or there is no outgoing screen.
    pub(crate) fn queue_screen_destroy(&mut self, outgoing: u32, incoming: u32) {
        if outgoing == 0 || outgoing == incoming {
            return;
        }
        let destroy = self.memory.r32(outgoing + 4);
        if destroy == 0 {
            return;
        }
        let parameter = self.screen_call_parameter(outgoing);
        self.pending_callbacks
            .push_back((destroy, vec![parameter], "screenDestroy"));
    }

    /// Push a screen onto the engine's screen stack. The firmware stack is
    /// keyed by screen: `vm_screen_stack_push_with_data_package` drops any
    /// existing entry for that screen before appending, so re-declaring the
    /// current screen only moves it to the top. Pushing a duplicate instead
    /// makes every stacked copy run its logic and render callbacks on every
    /// frame — B/三国群殴传.CBE (issue #166) re-declares its level-select
    /// screen each frame, which grew the stack without bound and redrew the
    /// whole map one extra time per frame (3.7e8 instructions over 130
    /// frames).
    pub(crate) fn push_screen_stack(&mut self, screen: u32) {
        if let Some(position) = self
            .screen_stack
            .iter()
            .position(|candidate| *candidate == screen)
        {
            self.screen_stack.remove(position);
        }
        self.screen_stack.push(screen);
    }

    pub(crate) fn handle_screen_service(&mut self, index: u32) {
        match index {
            0 | 2 | 3 => {
                let screen = self.register(0);
                if screen != 0 {
                    // Switching away from a screen must release what its load
                    // callback built: the engine's second screen slot is the
                    // destroy callback pairing the initializer. Without it a
                    // re-entered screen keeps its previous life's state —
                    // B/碰嘭球.CBE (issue #189) carried stale bubble records
                    // across a level re-entry, and the level's search-table
                    // rebuild then wrote their out-of-board coordinates past
                    // its table into the guest's callback records, faulting
                    // the machine on the next dispatch.
                    self.queue_screen_destroy(self.pending_screen, screen);
                    if let Some(current) = self.screen_stack.last_mut() {
                        *current = screen;
                    } else {
                        self.screen_stack.push(screen);
                    }
                    self.pending_screen = screen;
                    self.memory.w32(SCREEN_IS_IN_QUIT, 0);
                }
                self.set_result(SCREEN_IS_IN_QUIT);
            }
            1 | 7 | 8 => {
                let requested = self.register(0);
                self.resource_load_screen = if requested != 0 {
                    requested
                } else {
                    self.pending_screen
                };
                self.resource_load_pending = true;
                self.set_result(0);
            }
            4 | 5 => {
                let screen = self.register(0);
                if screen != 0 {
                    if index == 5 {
                        self.screen_contexts.insert(screen, self.register(1));
                    } else {
                        self.screen_contexts.remove(&screen);
                    }
                    let previous = self.pending_screen;
                    if previous != 0 && previous != self.active_screen {
                        let parameter = self.screen_call_parameter(previous);
                        for (offset, tag) in [(0, "screenInit"), (24, "screenLoadResource")] {
                            let callback = self.memory.r32(previous + offset);
                            if callback != 0 {
                                self.pending_callbacks
                                    .push_back((callback, vec![parameter], tag));
                            }
                        }
                    }
                    self.push_screen_stack(screen);
                    self.pending_screen = screen;
                    self.memory.w32(SCREEN_IS_IN_QUIT, 0);
                }
                self.set_result(0);
            }
            6 => {
                let screen = self.register(0);
                let removed = self
                    .screen_stack
                    .iter()
                    .rposition(|candidate| *candidate == screen)
                    .map(|position| {
                        self.screen_stack.remove(position);
                        true
                    })
                    .unwrap_or(false);
                // A popped root screen can commit installation state in its
                // destructor. Capture its context before removing the mapping.
                if removed && self.active_screen == screen && self.screen_stack.is_empty() {
                    self.queue_screen_destroy(screen, 0);
                }
                if !self.screen_stack.contains(&screen) {
                    self.screen_contexts.remove(&screen);
                }
                if removed && (self.active_screen == screen || self.pending_screen == screen) {
                    self.pending_screen = self.screen_stack.last().copied().unwrap_or(0);
                    self.active_screen = self.pending_screen;
                    // Revealing a suspended screen must not repeat its startup flow.
                    self.screen_initialized = self.pending_screen != 0;
                }
                self.set_result(u32::from(removed));
            }
            9 => self.set_result(u32::from(
                self.screen_stack.last().copied() == Some(self.register(0)),
            )),
            10 => self.set_result(u32::from(
                self.screen_stack.first().copied() == Some(self.register(0)),
            )),
            _ => self.set_result(0),
        }
    }

    pub(crate) fn handle_df_engine_service(&mut self, index: u32) {
        match index {
            4 => self.initialize_record(),
            8 => {
                self.memory.w32(DREAM_FACTORY_PACKAGE_SLOT, 0);
                self.memory
                    .w32(DREAM_FACTORY_MEMORY_BLOCK_SLOT, MEMORY_BLOCK_PTR);
                self.set_result(0);
            }
            10 => {
                let package = self.register(0);
                let capacity = self.register(1);
                self.initialize_data_package(package, capacity);
            }
            // F_4 map-buffer plumbing: the inits create the engine buffers
            // and the getters hand them out on demand.  Returning zero left
            // callers with a NULL buffer whose next method load jumped
            // through a bx thunk to 0x00000000.
            1 => {
                self.ensure_df_render_buffer();
                self.set_result(0);
            }
            2 => {
                self.ensure_df_vscroll_buffer();
                self.set_result(0);
            }
            11 => {
                let buffer = self.ensure_df_vscroll_buffer();
                self.set_result(buffer);
            }
            12 => {
                let buffer = self.ensure_df_render_buffer();
                self.set_result(buffer);
            }
            14 => {
                let panel = self.register(0);
                let kind = self.register(1) as i16;
                let rect = self.register(2);
                let size = self.framebuffer_size();
                invalidate_panel(&mut self.memory, panel, kind, rect, size);
                self.set_result(0);
            }
            // F_4 exposes the same initDF* builders as the gameold method
            // table (F_0 slots 0x12c / 0x13c / 0x1b4).  The service path
            // used to return zero without building the object, so callers
            // stored a NULL handle and crashed on the first method call
            // through their bx thunk.  Route to the shared implementations.
            3 | 7 | 9 => {
                let slot = match index {
                    3 => 0x012c, // initDFPictureLibrary
                    7 => 0x013c, // initDFWindows
                    _ => 0x01b4, // initDFActor
                };
                let stub = Self::method_stub_address(METHOD_KIND_GAMEOLD, slot) & !1;
                self.handle_method_stub(stub);
            }
            _ => self.set_result(0),
        }
    }

    /// Create-on-demand: the DF map render buffer the F_4 getter returns.
    /// Sized for a full 240x400 RGB565 frame with headroom; zero-filled so
    /// guest field reads see a cleared structure.
    fn ensure_df_render_buffer(&mut self) -> u32 {
        if self.df_render_buffer == 0 {
            let buffer = self.allocate(0x30000);
            if buffer != 0 {
                let zeros = vec![0u8; 0x30000];
                self.memory.write_bytes(buffer, &zeros);
            }
            self.df_render_buffer = buffer;
        }
        self.df_render_buffer
    }

    /// Create-on-demand: the scene scroll buffer (smaller working set).
    fn ensure_df_vscroll_buffer(&mut self) -> u32 {
        if self.df_vscroll_buffer == 0 {
            let buffer = self.allocate(0x10000);
            if buffer != 0 {
                let zeros = vec![0u8; 0x10000];
                self.memory.write_bytes(buffer, &zeros);
            }
            self.df_vscroll_buffer = buffer;
        }
        self.df_vscroll_buffer
    }
}

#[cfg(test)]
mod tests {
    use super::invalidate_panel;
    use crate::machine::memory::MachineMemory;
    use crate::machine::CoolbarMachine;
    use armv4t_emu::Memory;

    #[test]
    fn re_declaring_the_current_screen_does_not_grow_the_stack() {
        let mut machine = CoolbarMachine::new_blank_for_tests();
        let screen = machine.allocate(0x40);
        machine.set_user_register(0, screen);

        // Screen-service index 4 is the engine's "add/push screen" request.
        // B/三国群殴传.CBE issues it for the screen it is already on once per
        // frame, so the push must be idempotent: the render loop walks the
        // whole stack every frame, and duplicates redraw the scene once per
        // stacked copy.
        //
        // The guest reloads r0 before every service call, and the handler
        // clobbers r0 with its result value, so restore the argument each
        // iteration — otherwise only the first call reaches the push path.
        for _ in 0..4 {
            machine.set_user_register(0, screen);
            machine.handle_screen_service(4);
        }

        assert_eq!(machine.screen_stack, [screen]);
        assert_eq!(machine.pending_screen, screen);
        assert!(machine.pending_callbacks.is_empty());
    }

    #[test]
    fn removing_the_last_active_screen_finalizes_it_once_with_its_context() {
        let mut machine = CoolbarMachine::new_blank_for_tests();
        let screen = machine.allocate(0x40);
        machine.memory.w32(screen + 4, 0x1235);
        machine.screen_contexts.insert(screen, 0x5678);
        machine.screen_stack.push(screen);
        machine.active_screen = screen;
        machine.pending_screen = screen;
        for _ in 0..2 {
            machine.set_user_register(0, screen);
            machine.handle_screen_service(6);
        }
        assert_eq!(
            machine.pending_callbacks.pop_front(),
            Some((0x1235, vec![0x5678], "screenDestroy"))
        );
        assert!(machine.pending_callbacks.is_empty());
    }

    #[test]
    fn reattaching_a_panel_preserves_the_child_and_sibling_links() {
        let mut machine = CoolbarMachine::new_blank_for_tests();
        let root = machine.allocate(0x48);
        let first = machine.allocate(0x48);
        let second = machine.allocate(0x48);

        for (parent, panel, slot) in [
            (root, first, 1),
            (root, second, 1),
            (root, first, 1),
            (root, second, 1),
            (first, second, 0),
            (root, root, 0),
            (first, first, 1),
        ] {
            machine.set_user_register(0, parent);
            machine.set_user_register(1, panel);
            machine.set_user_register(2, slot);
            machine.handle_panel_service(0x28).unwrap();
        }

        assert_eq!(machine.memory.r32(root + 36), first);
        assert_eq!(machine.memory.r32(root + 32), 0);
        assert_eq!(machine.memory.r32(first + 32), second);
        assert_eq!(machine.memory.r32(first + 36), 0);
        assert_eq!(machine.memory.r32(second + 32), 0);
    }

    #[test]
    fn panel_invalidation_clips_and_queues_dirty_rectangle() {
        let mut memory = MachineMemory::new(true);
        memory.map(0x1000, 0x1000, false);
        memory.w32(0x1004, 0);
        memory.w32(0x1008, 1);
        memory.w32(0x100c, 0x1100);
        memory.w32(0x1100, 0x1200);
        memory.w16(0x1300, (-8_i16) as u16);
        memory.w16(0x1302, 10);
        memory.w16(0x1304, 20);
        memory.w16(0x1306, 30);

        invalidate_panel(&mut memory, 0x1000, 4, 0x1300, (240, 400));

        assert_eq!(memory.r32(0x1004), 1);
        assert_eq!(memory.r16(0x1300), 0);
        assert_eq!(memory.r16(0x1304), 12);
        assert_eq!(memory.r16(0x1200), 0);
        assert_eq!(memory.r16(0x1204), 12);
        assert_eq!(memory.r16(0x1206), 30);
    }
}
