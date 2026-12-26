//! Guest framebuffer drawing: LCD services, blits, rects, and text.

use armv4t_emu::{reg, Memory};
use encoding_rs::GBK;
use log::warn;

use super::{
    clip_axis, image_payload, service_trace_enabled, signed_coord, CoolbarMachine,
    DREAM_FACTORY_PACKAGE_SLOT, HEAP_SIZE, MANAGER_BASE, METHOD_KIND_AUTO, METHOD_KIND_GAMEOLD,
    SCREEN_IMAGE, SCREEN_IMAGE_STRUCT,
};
use crate::image_decoder;

const IMAGE_ALPHA_TAG: u32 = 0x414c5048;
const IMAGE_ALPHA_BITS_TAG: u32 = 0x414c5031;
/// Images with firmware alpha use a UCS-2 codec
/// name followed by a pitch-strided RGB565 plane and one alpha byte per
/// pixel. The guest-side sprite blitter skips `2 * strlen(name)` bytes and
/// reads the alpha plane at that offset plus `2 * pitch * height`.
const IMAGE_CODEC_NAME: &str = "coolbar_png";
const IMAGE_ALPHA_BYTE_KIND: u8 = 3;
const IMAGE_ALPHA_KIND_ALT: u8 = 0x17;
/// Image resources above this many pixels keep the compact bit mask. Only
/// sprite-sized images go through the guest's rotated sprite blitter; decoded
/// full-screen backgrounds and overlays are drawn through the host image
/// services, which understand the compact mask. Giving every large transparent
/// image a byte alpha plane exhausts the 4 MiB guest heap once a title reloads
/// its image set.
const IMAGE_FIRMWARE_ALPHA_MAX_PIXELS: u32 = 16 * 1024;
const LCD_EMPTY_TEXT: u32 = MANAGER_BASE + 0x7f00;

fn image_codec_name_bytes() -> u32 {
    IMAGE_CODEC_NAME.encode_utf16().count() as u32 * 2
}

impl CoolbarMachine {
    // ---- old-lib drawing API (F_0 0x00..0x3c) ----
    //
    // The native (big-endian, preferred-address) games ask native dispatch
    // sid 82 for a copy of the gameold table, keep it in their own buffer,
    // and call the drawing slots straight out of it.  These slots were
    // previously unimplemented: calls landed on generic stubs that allocated
    // memory instead of drawing, which is why those games stayed on a blank
    // framebuffer while the reference rendered their menus.

    /// Intersect the old-lib clip rectangle with the given rectangle; an
    /// empty intersection collapses the clip like the reference.
    fn oldlib_and_clip(&mut self, x: i32, y: i32, w: i32, h: i32) {
        let [x0, y0, x1, y1] = self.oldlib_clip;
        if x + w >= x0 && y + h >= y0 && x1 >= x && y1 >= y {
            let (mut nx, mut ny, mut nw, mut nh) = (x, y, w, h);
            if x0 > nx {
                nw -= x0 - nx;
                nx = x0;
            }
            if y0 > ny {
                nh -= y0 - ny;
                ny = y0;
            }
            if nx + nw > x1 {
                nw = x1 - nx;
            }
            if ny + nh > y1 {
                nh = y1 - ny;
            }
            let (nw, nh) = (nw.max(0), nh.max(0));
            self.oldlib_clip = [nx, ny, nx + nw, ny + nh];
        } else {
            self.oldlib_clip = [0, 0, 0, 0];
        }
    }

    /// Clipped blit onto the framebuffer through the old-lib clip rectangle.
    #[allow(clippy::too_many_arguments)]
    fn oldlib_blit(
        &mut self,
        source: u32,
        mut source_x: i32,
        mut source_y: i32,
        mut width: i32,
        mut height: i32,
        mut destination_x: i32,
        mut destination_y: i32,
        transparent: bool,
    ) {
        if source == 0 {
            return;
        }
        let [x0, y0, x1, y1] = self.oldlib_clip;
        if !(destination_x + width > x0 && destination_y + height > y0) {
            return;
        }
        if x0 > destination_x {
            width -= x0 - destination_x;
            source_x += x0 - destination_x;
            destination_x = x0;
        }
        if y0 > destination_y {
            height -= y0 - destination_y;
            source_y += y0 - destination_y;
            destination_y = y0;
        }
        if destination_x + width > x1 {
            width = x1 - destination_x;
        }
        if width <= 0 {
            return;
        }
        if destination_y + height > y1 {
            height = y1 - destination_y;
        }
        if height <= 0 {
            return;
        }
        self.blit_image(
            SCREEN_IMAGE_STRUCT,
            source,
            source_x,
            source_y,
            width,
            height,
            destination_x,
            destination_y,
            transparent,
        );
    }

    /// DrawImageWithClip / DrawImageClipAndAlpha (F_0 0x04 / 0x08):
    /// (image, sx, sy, w, h, dx, dy) with the halves packed in the low 16
    /// bits of each register.
    pub(crate) fn draw_image_with_clip(&mut self, transparent: bool) {
        let source = self.register(0);
        let source_x = signed_coord(self.register(1));
        let source_y = signed_coord(self.register(2));
        let width = signed_coord(self.register(3));
        let height = signed_coord(self.argument(4));
        let destination_x = signed_coord(self.argument(5));
        let destination_y = signed_coord(self.argument(6));
        self.oldlib_blit(
            source,
            source_x,
            source_y,
            width,
            height,
            destination_x,
            destination_y,
            transparent,
        );
        self.set_result(0);
    }

    /// DrawFullScreen (F_0 0x0c): copy the image straight into the
    /// framebuffer and adopt it as the new clip rectangle.
    pub(crate) fn draw_full_screen(&mut self) {
        let image = self.register(0);
        if image == 0 {
            self.set_result(0);
            return;
        }
        let (width, height) = self.image_dims(image);
        let source_pitch = width as u32;
        let width = width.clamp(0, self.display_surface.width as i32);
        let height = height.clamp(0, self.display_surface.height as i32);
        self.oldlib_clip = [0, 0, width, height];
        let pixels = self.memory.r32(image);
        let pixels = if pixels != 0
            && matches!(
                self.memory.r8(image + self.image_kind_offset()),
                IMAGE_ALPHA_BYTE_KIND | IMAGE_ALPHA_KIND_ALT
            ) {
            pixels + image_codec_name_bytes()
        } else {
            pixels
        };
        if pixels != 0 {
            for y in 0..height {
                for x in 0..width {
                    let value = self
                        .memory
                        .r16(pixels + (y as u32 * source_pitch + x as u32) * 2);
                    self.memory.w16(
                        SCREEN_IMAGE + (y as u32 * self.display_surface.stride() + x as u32) * 2,
                        value,
                    );
                }
            }
        }
        self.set_result(0);
    }

    /// DrawNumber (F_0 0x10): draw a signed decimal number from a glyph
    /// strip; each digit is a cw x ch cell starting at the strip origin.
    pub(crate) fn draw_number_service(&mut self) {
        let image = self.register(0);
        let number = self.register(1) as i32;
        let cell_width = signed_coord(self.register(2));
        let cell_height = signed_coord(self.register(3));
        let gap = signed_coord(self.argument(4));
        let x = signed_coord(self.argument(5));
        let y = signed_coord(self.argument(6));
        let align = self.argument(7);
        if image == 0 || cell_width <= 0 || cell_height <= 0 {
            self.set_result(0);
            return;
        }
        let value = number.unsigned_abs();
        let mut digits = 1i32;
        let mut probe = value;
        while probe / 10 != 0 {
            probe /= 10;
            digits += 1;
        }
        if number < 0 {
            digits += 1;
        }
        let total = digits * cell_width + (digits - 1) * gap;
        let mut position = match align {
            0 => x + total - cell_width,
            1 => total / 2 + x - cell_width,
            2 => x - cell_width,
            _ => 0,
        };
        if value == 0 {
            self.oldlib_blit(image, 0, 0, cell_width, cell_height, position, y, true);
            self.set_result(0);
            return;
        }
        let mut remaining = value;
        loop {
            let digit = remaining % 10;
            remaining /= 10;
            self.oldlib_blit(
                image,
                (digit as i32) * cell_width,
                0,
                cell_width,
                cell_height,
                position,
                y,
                true,
            );
            position -= cell_width + gap;
            if remaining == 0 {
                break;
            }
        }
        self.set_result(0);
    }

    /// DrawUI (F_0 0x14): nine-slice stretch of a 3x3 (or n x n) UI skin.
    pub(crate) fn draw_ui(&mut self) {
        let image = self.register(0);
        let x = signed_coord(self.register(1));
        let y = signed_coord(self.register(2));
        let width = signed_coord(self.register(3));
        let height = signed_coord(self.argument(4));
        let n = signed_coord(self.argument(5));
        if image == 0 || n <= 0 {
            self.set_result(0);
            return;
        }
        let (image_width, image_height) = self.image_dims(image);
        let cell_width = image_width / n;
        let cell_height = image_height / n;
        if cell_width <= 0 || cell_height <= 0 {
            self.set_result(0);
            return;
        }
        let columns = (width + cell_width - 1) / cell_width;
        let rows = (height + cell_height - 1) / cell_height;
        let saved = self.oldlib_clip;
        self.oldlib_and_clip(x, y, width, height);
        let middle = n - 2;
        let right = x + width - cell_width;
        let last = cell_width * (middle + 1);
        let modulo = |value: i32| -> i32 {
            if middle <= 0 {
                0
            } else {
                value % middle
            }
        };
        for row in 0..=rows {
            let (source_y, destination_y) = if row == 0 {
                (0, y)
            } else if row == rows {
                (cell_height * (middle + 1), y + height - cell_height)
            } else {
                ((modulo(row - 1) + 1) * cell_height, row * cell_height + y)
            };
            self.oldlib_blit(
                image,
                0,
                source_y,
                cell_width,
                cell_height,
                x,
                destination_y,
                false,
            );
            for column in 1..columns {
                self.oldlib_blit(
                    image,
                    (modulo(column - 1) + 1) * cell_width,
                    source_y,
                    cell_width,
                    cell_height,
                    column * cell_width + x,
                    destination_y,
                    false,
                );
            }
            self.oldlib_blit(
                image,
                last,
                source_y,
                cell_width,
                cell_height,
                right,
                destination_y,
                false,
            );
        }
        self.oldlib_clip = saved;
        self.set_result(0);
    }

    /// DrawUIFourXRepeat (F_0 0x18): tile a two-cell (checker) strip.
    pub(crate) fn draw_ui_four_x_repeat(&mut self) {
        let image = self.register(0);
        let x = signed_coord(self.register(1));
        let y = signed_coord(self.register(2));
        let width = signed_coord(self.register(3));
        let height = signed_coord(self.register(4));
        if image == 0 {
            self.set_result(0);
            return;
        }
        let (image_width, image_height) = self.image_dims(image);
        let cell_width = image_width >> 1;
        let cell_height = image_height;
        let saved = self.oldlib_clip;
        self.oldlib_and_clip(x, y, width, height);
        let mut row = 0i32;
        let mut destination_y = y;
        while cell_height > 0 && cell_width > 0 && destination_y < y + height {
            let mut column = 0i32;
            let mut destination_x = x;
            while destination_x < x + width {
                let source_x = if (column + row) & 1 != 0 {
                    cell_width
                } else {
                    0
                };
                self.oldlib_blit(
                    image,
                    source_x,
                    0,
                    cell_width,
                    cell_height,
                    destination_x,
                    destination_y,
                    false,
                );
                destination_x += cell_width;
                column += 1;
            }
            destination_y += cell_height;
            row += 1;
        }
        self.oldlib_clip = saved;
        self.set_result(0);
    }

    /// DrawUISingleRepeat (F_0 0x1c): tile a single cell across the rect.
    pub(crate) fn draw_ui_single_repeat(&mut self) {
        let image = self.register(0);
        let x = signed_coord(self.register(1));
        let y = signed_coord(self.register(2));
        let width = signed_coord(self.register(3));
        let height = signed_coord(self.register(4));
        if image == 0 {
            self.set_result(0);
            return;
        }
        let (cell_width, cell_height) = self.image_dims(image);
        let saved = self.oldlib_clip;
        self.oldlib_and_clip(x, y, width, height);
        let right = x + width;
        let bottom = y + height;
        let mut destination_y = y;
        while cell_height > 0 && cell_width > 0 && bottom >= destination_y {
            let mut destination_x = x;
            while right >= destination_x {
                self.oldlib_blit(
                    image,
                    0,
                    0,
                    cell_width,
                    cell_height,
                    destination_x,
                    destination_y,
                    false,
                );
                destination_x += cell_width;
            }
            destination_y += cell_height;
        }
        self.oldlib_clip = saved;
        self.set_result(0);
    }

    /// DrawUIHorizontal (F_0 0x20): three-slice horizontal stretch.
    pub(crate) fn draw_ui_horizontal(&mut self) {
        let image = self.register(0);
        let x = signed_coord(self.register(1));
        let y = signed_coord(self.register(2));
        let width = signed_coord(self.register(3));
        if image == 0 {
            self.set_result(0);
            return;
        }
        let (image_width, cell_height) = self.image_dims(image);
        let cell_width = image_width / 3;
        if cell_width <= 0 {
            self.set_result(0);
            return;
        }
        let columns = (width + cell_width - 1) / cell_width;
        let saved = self.oldlib_clip;
        self.oldlib_and_clip(x, y, width, cell_height);
        self.oldlib_blit(image, 0, 0, cell_width, cell_height, x, y, false);
        for column in 1..columns {
            self.oldlib_blit(
                image,
                cell_width,
                0,
                cell_width,
                cell_height,
                column * cell_width + x,
                y,
                false,
            );
        }
        self.oldlib_blit(
            image,
            2 * cell_width,
            0,
            cell_width,
            cell_height,
            x + width - cell_width,
            y,
            false,
        );
        self.oldlib_clip = saved;
        self.set_result(0);
    }

    /// IMG_Destory (F_0 0x28): free the image's pixel data. The reference
    /// (`vm_IMG_Destory`) only releases the pixels and clears the 12-byte
    /// header when the image's kind byte at +8 is one of the heap-owned
    /// kinds {1, 3, 4}; anything else is left untouched and the kind byte
    /// itself is returned. Sharing this guard matters: guest screen-destroy
    /// callbacks run IMG_Destory on images that outlive the screen, and an
    /// unconditional free (or the unhandled-slot stub fill) wipes data the
    /// next screen still draws.
    pub(crate) fn release_oldlib_image(&mut self) {
        let image = self.register(0);
        if image != 0 && image != SCREEN_IMAGE_STRUCT {
            let kind = self.memory.r8(image + 8);
            if matches!(kind, 1 | 3 | 4) {
                let pixels = self.memory.r32(image);
                if pixels != 0 {
                    self.deallocate(pixels);
                }
                self.memory.w32(image, 0);
                self.memory.w32(image + 4, 0);
                self.memory.w32(image + 8, 0);
                self.set_result(0);
                return;
            }
            self.set_result(u32::from(kind));
            return;
        }
        self.set_result(0);
    }

    /// SetClip (F_0 0x38): (x, y, w, h); returns the bottom edge.
    pub(crate) fn set_oldlib_clip(&mut self) {
        let x = signed_coord(self.register(0));
        let y = signed_coord(self.register(1));
        let width = signed_coord(self.register(2));
        let height = signed_coord(self.register(3));
        self.observe_display_rect(x, y, width, height);
        self.oldlib_clip = [x, y, x + width, y + height];
        self.set_result(((y + height) as u32) & 0xffff);
    }

    /// IMG_GetHeight (F_0 0x3c).
    pub(crate) fn oldlib_image_height(&mut self) {
        let image = self.register(0);
        let height = if image == 0 {
            0
        } else {
            self.image_dims(image).1 as u32 & 0xffff
        };
        self.set_result(height);
    }

    /// DrawString (F_0 0x24): (string, len16, x, y, color888).
    pub(crate) fn draw_string_oldlib(&mut self) {
        let string = self.register(0);
        let length = signed_coord(self.register(1));
        let x = signed_coord(self.register(2));
        let y = signed_coord(self.register(3));
        let rgb = self.register(4);
        let color =
            ((((rgb >> 19) & 31) << 11) | (((rgb >> 10) & 63) << 5) | ((rgb >> 3) & 31)) as u16;
        let mut bytes = self.read_c_bytes(string, 4096);
        if length >= 0 {
            bytes.truncate(length as usize);
        }
        self.draw_text_bytes(&bytes, x, y, color);
        self.set_result(0);
    }

    /// Legacy rectangles ignore the graphics handle and target the LCD.
    pub(crate) fn draw_oldlib_rectangle(&mut self, outline: bool) {
        let x = signed_coord(self.register(1));
        let y = signed_coord(self.register(2));
        let width = signed_coord(self.register(3));
        let height = signed_coord(self.argument(4));
        let color = self.argument(5) as u16;
        self.paint_rect(
            x,
            y,
            width,
            height,
            color,
            outline,
            self.display_surface.width as i32,
            self.display_surface.height as i32,
            SCREEN_IMAGE,
        );
        self.set_result(0);
    }

    /// Native Unicode text requests carry coordinates and byte length in a record.
    pub(crate) fn draw_native_ucs2_text(&mut self, argument: u32) {
        if argument == 0 {
            return;
        }
        let source = self.memory.r32(argument + 8);
        let count = u32::from(self.memory.r16(argument + 12)) / 2;
        if source == 0 {
            return;
        }
        let mut units = Vec::new();
        for index in 0..count {
            let unit = self.memory.r16(source + index * 2);
            if unit == 0 {
                break;
            }
            units.push(unit);
        }
        let text = String::from_utf16_lossy(&units);
        let bytes = GBK.encode(&text).0;
        let x = self.memory.r16(argument + 4) as i16 as i32;
        let y = self.memory.r16(argument + 6) as i16 as i32;
        let color = self.memory.r16(argument + 14);
        self.draw_text_bytes_on_image(SCREEN_IMAGE_STRUCT, &bytes, x, y, color);
    }

    /// Native DrawStringEx: (image, text, len16, x, y, color888).
    pub(crate) fn draw_string_on_image_oldlib(&mut self) {
        let image = self.register(0);
        let length = signed_coord(self.register(2));
        let mut bytes = self.read_c_bytes(self.register(1), 4096);
        if length >= 0 {
            bytes.truncate(length as usize);
        }
        let rgb = self.argument(5);
        let color =
            ((((rgb >> 19) & 31) << 11) | (((rgb >> 10) & 63) << 5) | ((rgb >> 3) & 31)) as u16;
        let y = signed_coord(self.argument(4));
        self.draw_text_bytes_on_image(image, &bytes, signed_coord(self.register(3)), y, color);
        self.set_result(0);
    }

    /// OldLib_064: (owner, text, x, y, width, height, RGB565).
    pub(crate) fn draw_oldlib_text_rectangle(&mut self) {
        let text = self.read_c_bytes(self.register(1), 4096);
        let x = signed_coord(self.register(2));
        let y = signed_coord(self.register(3));
        let width = (self.argument(4).wrapping_add(15) & 0xffff) as i32;
        let height = (self.argument(5) & 0xffff) as i32;
        let color = self.argument(6) as u16;
        let mut lines = 0;
        let mut start = 0;
        let mut offset = 0;
        let mut line_width = 0;
        let mut full_width = 0;
        while offset < text.len() {
            let count = if text[offset] >= 0x80 && offset + 1 < text.len() {
                2
            } else {
                1
            };
            let glyph_width = if count == 2 { 16 } else { 8 };
            if width != 0 && line_width + glyph_width > width && offset > start {
                if height != 0 && (lines + 1) * 16 > height {
                    break;
                }
                self.draw_text_bytes(&text[start..offset], x, y + lines * 16, color);
                lines += 1;
                start = offset;
                line_width = 0;
            }
            line_width += glyph_width;
            full_width += glyph_width;
            offset += count;
        }
        if offset > start && (height == 0 || (lines + 1) * 16 <= height) {
            self.draw_text_bytes(&text[start..offset], x, y + lines * 16, color);
            lines += 1;
        }
        while offset < text.len() {
            let count = if text[offset] >= 0x80 && offset + 1 < text.len() {
                2
            } else {
                1
            };
            full_width += if count == 2 { 16 } else { 8 };
            offset += count;
        }
        let cap = if width == 0 { 0xffff } else { width };
        self.set_result(((lines as u32) << 16) | full_width.min(cap) as u32);
    }

    pub(crate) fn handle_textbox_method(&mut self, offset: u32) {
        let textbox = self.register(0);
        if textbox == 0 {
            self.set_result(0);
            return;
        }
        match offset {
            0x1c => {
                for i in 0..4u32 {
                    let value = if i < 3 {
                        self.register(i as u8 + 1)
                    } else {
                        self.memory.r32(self.register(reg::SP))
                    };
                    self.memory.w16(textbox + 20 + i * 2, value as u16);
                }
            }
            0x20 | 0x34 => {
                self.memory.w16(
                    textbox + if offset == 0x20 { 6 } else { 4 },
                    self.register(1) as u16,
                );
            }
            0x24 => {
                let text = self.register(1);
                let width = self.memory.r16(textbox + 24) as i16 as i32;
                let height = self.memory.r16(textbox + 26) as i16 as i32;
                let line_height = self.memory.r16(textbox + 6).max(1) as i32;
                let bytes = self.read_c_bytes(text, 65535);
                let mut lines = Vec::new();
                let (mut start, mut position, mut pixels) = (0usize, 0usize, 0i32);
                while position < bytes.len() && lines.len() < 127 {
                    if bytes[position] == b'\n' {
                        lines.push((start, position - start));
                        position += 1;
                        start = position;
                        pixels = 0;
                        continue;
                    }
                    let count = if bytes[position] & 0x80 != 0 && position + 1 < bytes.len() {
                        2
                    } else {
                        1
                    };
                    let glyph_width = if count == 2 { 16 } else { 8 };
                    if position > start
                        && (pixels + glyph_width > width || position + count - start > 255)
                    {
                        lines.push((start, position - start));
                        start = position;
                        pixels = 0;
                        if lines.len() == 127 {
                            break;
                        }
                    }
                    pixels += glyph_width;
                    position += count;
                }
                if position > start && lines.len() < 127 {
                    lines.push((start, position - start));
                }
                if width <= 0 || height <= 0 || text == 0 {
                    lines.clear();
                }
                for field in [8, 12] {
                    let allocation = self.memory.r32(textbox + field);
                    self.deallocate(allocation);
                    self.memory.w32(textbox + field, 0);
                }
                let starts = self.allocate((lines.len() as u32 * 2).max(2));
                let lengths = self.allocate((lines.len() as u32).max(1));
                self.memory.w32(textbox, text);
                self.memory.w32(textbox + 8, starts);
                self.memory.w32(textbox + 12, lengths);
                for (i, (start, length)) in lines.iter().enumerate() {
                    self.memory.w16(starts + i as u32 * 2, *start as u16);
                    self.memory.w8(lengths + i as u32, *length as u8);
                }
                let per_page = (height / line_height).clamp(1, 127) as usize;
                self.memory.w8(textbox + 16, lines.len() as u8);
                self.memory.w8(textbox + 17, per_page as u8);
                self.memory
                    .w8(textbox + 18, lines.len().div_ceil(per_page) as u8);
                self.memory.w8(textbox + 19, 0);
            }
            0x28 | 0x2c => {
                let image = if offset == 0x2c {
                    self.register(1)
                } else {
                    SCREEN_IMAGE_STRUCT
                };
                let rgb = self.register(if offset == 0x2c { 2 } else { 1 });
                let color = ((((rgb >> 19) & 31) << 11)
                    | (((rgb >> 10) & 63) << 5)
                    | ((rgb >> 3) & 31)) as u16;
                let text = self.memory.r32(textbox);
                let starts = self.memory.r32(textbox + 8);
                let lengths = self.memory.r32(textbox + 12);
                let lines = self.memory.r8(textbox + 16) as u32;
                let per_page = self.memory.r8(textbox + 17) as u32;
                let first = self.memory.r8(textbox + 19) as u32 * per_page;
                let style = self.memory.r16(textbox + 4);
                let width = self.memory.r16(textbox + 24) as i16 as i32;
                let height = self.memory.r16(textbox + 26) as i16 as i32;
                let x = self.memory.r16(textbox + 20) as i16 as i32;
                let mut y = self.memory.r16(textbox + 22) as i16 as i32;
                let step = self.memory.r16(textbox + 6) as i32;
                let count = lines.saturating_sub(first).min(per_page);
                if style & 4 != 0 {
                    y += (height - step * count as i32).max(0) / 2;
                }
                for line in first..first + count {
                    let start = self.memory.r16(starts + line * 2) as u32;
                    let length = self.memory.r8(lengths + line) as usize;
                    let mut bytes = self.read_c_bytes(text + start, length as u32);
                    bytes.truncate(length);
                    let (decoded, _, _) = GBK.decode(&bytes);
                    let text_width: i32 = decoded
                        .chars()
                        .map(|c| unifont::get_glyph(c).map_or(16, |g| g.get_width() as i32))
                        .sum();
                    let dx = if style & 2 != 0 {
                        (width - text_width).max(0) / 2
                    } else {
                        0
                    };
                    self.draw_text_bytes_with_height(
                        image,
                        &bytes,
                        x + dx,
                        y,
                        color,
                        (step - 2).clamp(1, 16),
                    );
                    y += step;
                }
            }
            0x30 => {
                for field in [8, 12] {
                    let pointer = self.memory.r32(textbox + field);
                    self.deallocate(pointer);
                    self.memory.w32(textbox + field, 0);
                }
                self.memory.w32(textbox, 0);
                self.memory.w32(textbox + 16, 0);
            }
            _ => {}
        }
        self.set_result(0);
    }

    #[allow(clippy::too_many_arguments)]
    fn blit_picture_library_image(
        &mut self,
        target: u32,
        image: u32,
        sx: i32,
        sy: i32,
        width: i32,
        height: i32,
        x: i32,
        y: i32,
        alpha: bool,
    ) {
        if self.uses_fixed_manager_abi() && target == SCREEN_IMAGE_STRUCT {
            // Fixed-manager callers crop glyph strips through the LCD descriptor.
            self.legacy_clipped_blit(target, image, sx, sy, width, height, x, y, alpha);
        } else {
            self.blit_image(target, image, sx, sy, width, height, x, y, alpha);
        }
    }

    pub(crate) fn handle_picture_library_method(&mut self, offset: u32) {
        let library = self.register(0);
        let argument = self.register(1);
        if library == 0 {
            self.set_result(u32::MAX);
            return;
        }
        let count = self.memory.r16(library + 20) as u32;
        let capacity = self.memory.r16(library + 8) as u32;
        let images = self.memory.r32(library + 16);
        let ids = self.memory.r32(library + 12);
        let mut target = self.memory.r32(library + 4);
        if target == 0 {
            target = SCREEN_IMAGE_STRUCT;
        }
        match offset {
            0x18 | 0x1c => {
                let resource_id = if offset == 0x1c {
                    let Some(id) = self.resource_id_by_name(argument) else {
                        self.set_result(u32::MAX);
                        return;
                    };
                    for index in 0..count {
                        if self.memory.r16(ids + index * 2) as u32 == id {
                            self.set_result(index);
                            return;
                        }
                    }
                    id
                } else {
                    u32::MAX
                };
                if count >= capacity || ids == 0 || images == 0 {
                    self.set_result(u32::MAX);
                    return;
                }
                let image = if offset == 0x1c {
                    let source = self.resource_by_id(resource_id);
                    self.create_image_from_stream(source, 0)
                } else {
                    let width = argument & 0xffff;
                    let height = self.register(2) & 0xffff;
                    let size = width
                        .next_multiple_of(4)
                        .saturating_mul(height)
                        .saturating_mul(2);
                    // A zero height is legitimate: the reference still
                    // registers the header-only image (data pointer null),
                    // and rejecting it leaves the guest's canvas slot unset
                    // so later scene draws silently target nothing.
                    if width == 0 || size > HEAP_SIZE as u32 {
                        self.set_result(u32::MAX);
                        return;
                    }
                    let header = self.image_header_len();
                    let image = self.allocate(header);
                    let pixels = if size > 0 { self.allocate(size) } else { 0 };
                    if pixels == 0 && size > 0 {
                        self.deallocate(image);
                        self.set_result(u32::MAX);
                        return;
                    }
                    if size > 0 {
                        self.memory.write_bytes(pixels, &vec![0; size as usize]);
                    }
                    self.memory.w32(image, pixels);
                    self.write_image_dims(image, width, height);
                    let kind = self.image_kind_offset();
                    self.memory.w8(image + kind, 1);
                    image
                };
                if image == 0 {
                    self.set_result(u32::MAX);
                    return;
                }
                self.memory.w32(images + count * 4, image);
                self.memory.w16(ids + count * 2, resource_id as u16);
                self.memory.w16(library + 20, (count + 1) as u16);
                self.set_result(count);
            }
            0x20 | 0x24 => {
                let index = argument & 0xffff;
                // Picture index -1 (0xffff) addresses the library's current
                // target surface, not a registered entry: 032 士兵突袭V10
                // (issue #106) sizes its HUD layout with PL_GetWidth(-1) /
                // PL_GetHeight(-1) immediately after recreating its library
                // each frame, then divides a layout constant by width/3 —
                // an empty-library zero there is a guaranteed division by
                // zero.  Answer with the target's dimensions (the lib+4
                // canvas, falling back to the screen image) for the
                // sentinel, and keep the registered-entry path unchanged.
                let (width, height) = if index == 0xffff {
                    self.image_dims(target)
                } else {
                    let image = if index < count {
                        self.memory.r32(images + index * 4)
                    } else {
                        0
                    };
                    if image == 0 {
                        (0, 0)
                    } else {
                        self.image_dims(image)
                    }
                };
                let size = if offset == 0x20 {
                    width as u32
                } else {
                    height as u32
                };
                self.set_result(size);
            }
            0x28 => {
                let x = signed_coord(argument);
                let y = signed_coord(self.register(2));
                let width = signed_coord(self.register(3));
                let stack = self.register(reg::SP);
                let height = signed_coord(self.memory.r32(stack));
                let color = self.memory.r32(stack + 4) as u16;
                let pixels = self.memory.r32(target);
                let (target_width, target_height) = self.image_dims(target);
                let [left, top, right, bottom] = self.oldlib_clip;
                let clipped_x = x.max(left);
                let clipped_y = y.max(top);
                self.paint_rect(
                    clipped_x,
                    clipped_y,
                    (x + width).min(right) - clipped_x,
                    (y + height).min(bottom) - clipped_y,
                    color,
                    false,
                    target_width,
                    target_height,
                    pixels,
                );
                self.set_result(0);
            }
            0x30 | 0x34 | 0x38 | 0x3c | 0x40 => {
                let index = argument & 0xffff;
                if index < count {
                    let image = self.memory.r32(images + index * 4);
                    let (image_width, image_height) = self.image_dims(image);
                    let (dx, dy, sx, sy, width, height) = if offset == 0x30 {
                        (0, 0, 0, 0, image_width, image_height)
                    } else if offset == 0x34 || offset == 0x38 {
                        (
                            signed_coord(self.register(2)),
                            signed_coord(self.register(3)),
                            0,
                            0,
                            image_width,
                            image_height,
                        )
                    } else {
                        let stack = self.register(reg::SP);
                        (
                            signed_coord(self.register(2)),
                            signed_coord(self.register(3)),
                            signed_coord(self.memory.r32(stack)),
                            signed_coord(self.memory.r32(stack + 4)),
                            signed_coord(self.memory.r32(stack + 8)),
                            signed_coord(self.memory.r32(stack + 12)),
                        )
                    };
                    self.blit_picture_library_image(
                        target,
                        image,
                        sx,
                        sy,
                        width,
                        height,
                        dx,
                        dy,
                        offset == 0x38 || offset == 0x40,
                    );
                }
                self.set_result(0);
            }
            0x44 => {
                let index = argument & 0xffff;
                let number = (self.register(2) as i32).to_string();
                let width = signed_coord(self.register(3));
                let height = signed_coord(self.argument(4));
                let x = signed_coord(self.argument(5));
                let y = signed_coord(self.argument(6));
                let alignment = self.argument(7);
                if index < count && width > 0 && height > 0 {
                    let image = self.memory.r32(images + index * 4);
                    let total = number.len() as i32 * width;
                    let left = match alignment {
                        1 => x - total / 2,
                        2 => x - total,
                        _ => x,
                    };
                    for (position, digit) in number.bytes().enumerate() {
                        let glyph = if digit == b'-' { 10 } else { digit - b'0' };
                        self.blit_picture_library_image(
                            target,
                            image,
                            i32::from(glyph) * width,
                            0,
                            width,
                            height,
                            left + position as i32 * width,
                            y,
                            true,
                        );
                    }
                }
                self.set_result(0);
            }
            0x4c => {
                self.memory.w32(library + 4, argument);
                let width = if argument == 0 {
                    self.display_surface.width
                } else {
                    self.image_dims(argument).0 as u32
                };
                self.set_result(width);
            }
            0x50 => {
                if self.memory.r8(library + 22) == 1 {
                    for index in 0..count {
                        let image = self.memory.r32(images + index * 4);
                        if image != 0 {
                            let pixels = self.memory.r32(image);
                            self.deallocate(pixels);
                            self.deallocate(image);
                        }
                    }
                    self.deallocate(ids);
                    self.deallocate(images);
                    let line = self.memory.r32(library);
                    self.deallocate(line);
                    self.memory.w32(library, 0);
                    self.memory.w32(library + 4, 0);
                    self.memory.w32(library + 12, 0);
                    self.memory.w32(library + 16, 0);
                    self.memory.w16(library + 20, 0);
                    self.memory.w8(library + 22, 0);
                }
                self.set_result(0);
            }
            _ => self.set_result(0),
        }
    }

    pub(crate) fn fill_screen_rect(&mut self, x: i32, y: i32, width: i32, height: i32, color: u16) {
        self.paint_rect(
            x,
            y,
            width,
            height,
            color,
            false,
            self.display_surface.width as i32,
            self.display_surface.height as i32,
            SCREEN_IMAGE,
        );
    }

    fn unpack_lcd_point(&self, packed: u32) -> (i32, i32) {
        let (low, high) = (signed_coord(packed), signed_coord(packed >> 16));
        if self.memory.is_big_endian() {
            (high, low)
        } else {
            (low, high)
        }
    }

    // Text-origin ABI, recovered from guest behavior (issue #45): games draw
    // progress/status text through a helper whose position never reaches
    // DrawText (index 10) directly. Instead the helper submits GetScreenImage
    // (index 1) immediately before each DrawText with the pen origin in r1 (x)
    // / r2 (y) and issues DrawText with zero coordinates. The measured origins
    // match the guest's intended layout exactly (僵尸先生 centers its installer
    // text on the 400-wide display and advances by the measured glyph width),
    // so index 1 latches the origin. Index 10 uses it only for context-only
    // callers without a valid target image; glyph caches retain local coordinates.
    pub(crate) fn handle_lcd_service(&mut self, index: u32) {
        match index {
            0 => self.set_result(SCREEN_IMAGE_STRUCT),
            1 => {
                // GetScreenImage also latches the pen origin for the DrawText
                // call that follows; see the module notes above handle_lcd_service.
                self.latched_text_origin = (
                    signed_coord(self.register(1)),
                    signed_coord(self.register(2)),
                );
                self.set_result(SCREEN_IMAGE);
            }
            5 => self.set_result(if self.register(0) == 0 { 8 } else { 16 }),
            6 | 8 | 72 | 81 | 83 => self.set_result(16),
            7 | 71 | 84 => {
                let bytes = self.lcd_text_bytes(self.register(0), index == 71);
                let (text, _, _) = GBK.decode(&bytes);
                let width = text
                    .chars()
                    .map(|character| {
                        unifont::get_glyph(character)
                            .map(|glyph| glyph.get_width() as u32)
                            .unwrap_or(16)
                    })
                    .sum();
                self.set_result(width);
            }
            9 | 54 | 63 | 64 | 86 => {
                let bytes = self.lcd_text_bytes(self.register(0), matches!(index, 63 | 64));
                let x = signed_coord(self.register(1));
                let y = signed_coord(self.register(2));
                let color = self.register(3) as u16;
                self.draw_text_bytes(&bytes, x, y, color);
                self.set_result(1);
            }
            10 => {
                let string = self.register(1);
                let raw_x = signed_coord(self.register(2));
                let raw_y = signed_coord(self.register(3));
                let target = self.register(0);
                let valid_target = if matches!(target, 0 | SCREEN_IMAGE | SCREEN_IMAGE_STRUCT) {
                    true
                } else {
                    let (width, height) = self.image_dims(target);
                    let pixels = self.memory.r32(target);
                    width > 0
                        && height > 0
                        && width <= 4096
                        && height <= 4096
                        && self
                            .memory
                            .region(
                                pixels,
                                (((width as u32 + 3) & !3) * height as u32 * 2) as usize,
                            )
                            .is_some()
                };
                // Valid image targets use local coordinates, including (0, 0).
                // Only legacy context-only callers need the screen-origin fallback.
                let uses_latched_origin =
                    !valid_target && raw_x == 0 && raw_y == 0 && self.latched_text_origin != (0, 0);
                let (x, y) = if uses_latched_origin {
                    self.latched_text_origin
                } else {
                    (raw_x, raw_y)
                };
                let color = self.argument(4) as u16;
                if service_trace_enabled(4, 10) {
                    let bytes = self.read_c_bytes(string, 256);
                    let (text, _, _) = GBK.decode(&bytes);
                    eprintln!("draw text x={x} y={y} color={color:04X} text={text:?}");
                }
                let bytes = self.read_c_bytes(string, 4096);
                let image = if uses_latched_origin {
                    SCREEN_IMAGE_STRUCT
                } else {
                    self.register(0)
                };
                self.draw_text_bytes_on_image(image, &bytes, x, y, color);
                self.set_result(1);
            }
            11 | 12 | 55 | 56 | 66..=69 | 87 | 88 => {
                let bytes = self.lcd_text_bytes(self.register(0), (66..=69).contains(&index));
                let x = signed_coord(self.register(1));
                let y = signed_coord(self.register(2));
                let width = signed_coord(self.register(3)).max(0);
                let aligned = matches!(index, 11 | 55 | 66 | 67 | 87);
                let color = self.argument(if aligned { 5 } else { 4 }) as u16;
                self.draw_text_bytes_clipped(
                    SCREEN_IMAGE_STRUCT,
                    &bytes,
                    x,
                    y,
                    color,
                    16,
                    Some((x, y, width, 16)),
                );
                self.set_result(1);
            }
            13 | 70 | 79 | 89 => self.draw_lcd_text_rectangle(matches!(index, 70 | 79)),
            65 | 85 => {
                let image = self.register(0);
                let bytes = self.lcd_text_bytes(self.register(1), index == 65);
                let x = signed_coord(self.register(2));
                let y = signed_coord(self.register(3));
                let color = self.argument(4) as u16;
                self.draw_text_bytes_on_image(image, &bytes, x, y, color);
                self.set_result(1);
            }
            14 | 15 => {
                let (x0, y0, x1, y1, color) = if index == 14 {
                    (
                        signed_coord(self.register(0)),
                        signed_coord(self.register(1)),
                        signed_coord(self.register(2)),
                        signed_coord(self.register(3)),
                        self.argument(4) as u16,
                    )
                } else {
                    let start = self.register(0);
                    let end = self.register(1);
                    let (x0, y0) = self.unpack_lcd_point(start);
                    let (x1, y1) = self.unpack_lcd_point(end);
                    (x0, y0, x1, y1, self.register(2) as u16)
                };
                self.draw_screen_line(x0, y0, x1, y1, color);
                self.set_result(1);
            }
            16 => {
                if !self.draw_packed_screen_rect(true) {
                    self.draw_rect(false, true);
                }
                self.set_result(1);
            }
            18 => {
                if !self.draw_packed_screen_rect(false) {
                    self.draw_rect(false, false);
                }
                self.set_result(1);
            }
            17 | 19 => {
                let x = signed_coord(self.register(0));
                let y = signed_coord(self.register(1));
                let width = signed_coord(self.register(2));
                let height = signed_coord(self.register(3));
                let extent = super::FRAME_WIDTH.max(super::FRAME_HEIGHT) as i32;
                if self.register(0) <= u16::MAX as u32
                    && (1 - extent..extent).contains(&x)
                    && (1 - extent..extent).contains(&y)
                    && (1 - extent..=extent).contains(&width)
                    && (1 - extent..=extent).contains(&height)
                {
                    let color = self.memory.r32(self.register(reg::SP)) as u16;
                    self.paint_rect(
                        x,
                        y,
                        width,
                        height,
                        color,
                        index == 17,
                        self.display_surface.width as i32,
                        self.display_surface.height as i32,
                        SCREEN_IMAGE,
                    );
                } else {
                    self.draw_rect(true, index == 17);
                }
                self.set_result(1);
            }
            22 => {
                let image_id = self.register(0);
                let output = self.register(1);
                let local_id = if image_id >= 0xfff {
                    image_id - 0xfff
                } else {
                    image_id
                };
                let result = if self.current_image_package != 0 {
                    self.create_image_from_data_package(
                        local_id,
                        self.current_image_package,
                        output,
                    )
                } else {
                    self.create_image_from_resource_index(local_id as usize, output)
                };
                self.set_result(result);
            }
            23 => self.set_result(0),
            24 => {
                self.draw_image_clip(false);
                self.set_result(1);
            }
            25 => {
                self.draw_image_clip(true);
                self.set_result(1);
            }
            26 | 28 => {
                let (x, y) = self.unpack_lcd_point(self.register(1));
                self.draw_image_at(self.register(0), x, y, index == 28);
                self.set_result(1);
            }
            27 => {
                self.draw_image_at(
                    self.register(0),
                    signed_coord(self.register(1)),
                    signed_coord(self.register(2)),
                    false,
                );
                self.set_result(1);
            }
            29 | 31 => {
                self.draw_image_packed(index == 31);
                self.set_result(1);
            }
            30 | 32 => {
                self.draw_image_full_clip(index == 32);
                self.set_result(1);
            }
            33 | 34 => {
                let image = self.register(0);
                let offset = if index == 33 { 4 } else { 6 };
                let result = self.memory.r16(image + offset) as u32;
                self.set_result(result);
            }
            35 => {
                let image = self.register(0);
                if image != 0 {
                    self.memory.w32(image, 0);
                    self.set_result(1);
                } else {
                    self.set_result(0);
                }
            }
            36 => self.set_result(1),
            38 => {
                let source = self.register(0);
                let destination = self.register(1);
                let capacity = self.register(2) as usize;
                if source == 0 || destination == 0 || capacity == 0 {
                    self.set_result(0);
                } else {
                    let bytes = self.read_c_bytes(source, 4096);
                    let (text, _, _) = GBK.decode(&bytes);
                    let units: Vec<u16> = text.encode_utf16().take(capacity - 1).collect();
                    for (index, unit) in units.iter().enumerate() {
                        self.memory.w16(destination + index as u32 * 2, *unit);
                    }
                    self.memory.w16(destination + units.len() as u32 * 2, 0);
                    self.set_result(units.len() as u32);
                }
            }
            44 => {
                let result = self.initialize_image_data_page(false);
                self.set_result(result);
            }
            41..=43 => {
                // Missing firmware strings are valid empty strings, never NULL.
                self.memory.w32(LCD_EMPTY_TEXT, 0);
                self.set_result(LCD_EMPTY_TEXT);
            }
            45 => {
                let result = self.initialize_image_data_page(true);
                self.set_result(result);
            }
            46 => {
                self.app_image_package = 0;
                self.inner_image_package = 0;
                self.current_image_package = 0;
                self.memory.w32(DREAM_FACTORY_PACKAGE_SLOT, 0);
                self.set_result(0);
            }
            47 => {
                let package = self.register(2);
                if package == 0 {
                    self.set_result(0);
                } else {
                    self.current_image_package = package;
                    self.memory.w32(DREAM_FACTORY_PACKAGE_SLOT, package);
                    if self.memory.r16(package + 8) == 0 {
                        self.initialize_data_package(package, 5);
                        self.load_main_resource_package(package);
                    }
                    let count = self.memory.r16(package + 8) as u32;
                    self.set_result(count);
                }
            }
            48 => {
                let result = self.create_image_from_data_package(
                    self.register(0),
                    self.register(1),
                    self.register(2),
                );
                self.set_result(result);
            }
            // Some embedded runtimes place stream decoding one slot later.
            49 | 50
                if index == 49
                    || (self.uses_fixed_manager_abi()
                        && self.register(1) != 0
                        && self
                            .memory
                            .region(self.register(1), self.image_header_len() as usize)
                            .is_some()) =>
            {
                let source = self.register(0);
                let output = self.register(1);
                let result = if index == 49 && self.is_image_id_call(source, output) {
                    self.create_image_from_data_package(source, output, self.register(2))
                } else {
                    // The LCD stream ABI exposes type-1 pixels directly even
                    // when the pointer aliases a mapped archive resource.
                    self.decode_guest_image_stream(source, output)
                };
                self.set_result(result);
            }
            57 => self.set_result(0),
            62 => self.set_result(16),
            // Touch-menu hit test: r0 packs the point and r1/r2 pack the
            // top-left and bottom-right corners in guest byte order. Nonzero
            // means the point is inside the inclusive rectangle.
            40 => {
                let (x, y) = self.unpack_lcd_point(self.register(0));
                let (left, top) = self.unpack_lcd_point(self.register(1));
                let (right, bottom) = self.unpack_lcd_point(self.register(2));
                let inside = x >= left && x <= right && y >= top && y <= bottom;
                self.set_result(u32::from(inside));
            }
            90..=92 => self.set_result(0),
            _ => self.set_result(0),
        }
    }

    /// Some fixed-manager titles are linked against an LCD table whose
    /// IMG_CreateImageFormIdEx sits at 0xC4 instead of 0xC0. Its call shape
    /// (a resource id plus a data package) is distinguishable from
    /// IMG_CreateImageFormStream, which passes an encoded stream pointer in
    /// the same register.
    fn is_image_id_call(&mut self, source: u32, package: u32) -> bool {
        source < 0x10000
            && self.memory.region(package, 0x20).is_some()
            && self.memory.r8(package) == 1
            && self.memory.r16(package + 8) != 0
    }

    pub(crate) fn create_image_from_stream(&mut self, source: u32, output: u32) -> u32 {
        if source == 0 {
            return 0;
        }
        if let Some(index) = self
            .resource_data
            .iter()
            .position(|pointer| *pointer == source)
        {
            return self.create_image_from_resource_index(index, output);
        }
        self.decode_guest_image_stream(source, output)
    }

    fn decode_guest_image_stream(&mut self, source: u32, output: u32) -> u32 {
        if source == 0 {
            return 0;
        }
        let Some(region) = self.memory.region(source, 1) else {
            return 0;
        };
        let offset = (source - region.base) as usize;
        // Guest file loaders also use static buffers outside the host heap.
        let available = region.data.len() - offset;
        let size = self
            .allocation_size(source)
            .map_or(available, |size| size as usize)
            .min(available)
            .min(HEAP_SIZE);
        let resource = region.data[offset..offset + size].to_vec();
        // Type-1 GIF streams expose RGB565 directly. Guest blitters read
        // from the first word and skip zero as a transparent color key.
        let raw_gif = resource.first() == Some(&1);
        self.create_image_from_bytes(&resource, "guest stream", output, raw_gif)
    }

    pub(crate) fn create_image_from_resource_index(
        &mut self,
        resource_index: usize,
        output: u32,
    ) -> u32 {
        let Some(host_resource) = self.resources.get(resource_index) else {
            return 0;
        };
        let resource = host_resource.data.clone();
        let name = host_resource.name.clone();
        self.create_image_from_bytes(&resource, &name, output, false)
    }

    fn create_image_from_bytes(
        &mut self,
        resource: &[u8],
        name: &str,
        output: u32,
        raw_gif: bool,
    ) -> u32 {
        let native_png = resource.first() == Some(&3);
        let encoded = image_payload(resource);
        let decoded = match image_decoder::decode_image(encoded) {
            Ok(decoded) => decoded,
            Err(error) => {
                if service_trace_enabled(4, 49) {
                    eprintln!(
                        "image resource {} decode failed (head={:02X?}): {error:#}",
                        name,
                        &resource[..resource.len().min(12)]
                    );
                }
                warn!("failed to decode CBE image resource: {error:#}");
                return 0;
            }
        };
        if decoded.width == 0
            || decoded.height == 0
            || decoded.width > u16::MAX as u32
            || decoded.height > u16::MAX as u32
        {
            return 0;
        }
        if service_trace_enabled(4, 49) {
            let opaque = decoded
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|pixel| pixel[3] >= 128)
                .count();
            eprintln!(
                "image resource {} decoded={}x{} opaque={opaque}",
                name, decoded.width, decoded.height
            );
        }
        let pitch = decoded.width.next_multiple_of(4);
        let pixel_count = pitch.saturating_mul(decoded.height);
        let transparent = decoded
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[3] < 128);
        let firmware_alpha =
            transparent && !raw_gif && pixel_count <= IMAGE_FIRMWARE_ALPHA_MAX_PIXELS;
        let name_bytes = image_codec_name_bytes();
        let alpha_bytes = if firmware_alpha {
            // The alpha plane is pitch-strided like the color plane, so it
            // needs pitch * height bytes, not width * height.
            pixel_count
        } else {
            pixel_count.div_ceil(8)
        };
        let pixels = if firmware_alpha {
            self.allocate(
                name_bytes
                    .saturating_add(pixel_count.saturating_mul(2))
                    .saturating_add(alpha_bytes),
            )
        } else {
            self.allocate(
                pixel_count
                    .saturating_mul(2)
                    .saturating_add(alpha_bytes)
                    .saturating_add(8),
            )
        };
        if pixels == 0 {
            return 0;
        }
        if firmware_alpha {
            for (index, unit) in IMAGE_CODEC_NAME.encode_utf16().enumerate() {
                self.memory.w16(pixels + index as u32 * 2, unit);
            }
            let plane = pixels + name_bytes;
            let alpha_plane = plane + pixel_count * 2;
            for y in 0..decoded.height {
                for x in 0..decoded.width {
                    let offset = ((y * decoded.width + x) * 4) as usize;
                    let alpha = decoded.data[offset + 3];
                    // Guest PNG transforms copy RGB565 pixels without the host mask.
                    let color = if native_png && alpha == 0 {
                        0
                    } else {
                        let red = decoded.data[offset] as u16;
                        let green = decoded.data[offset + 1] as u16;
                        let blue = decoded.data[offset + 2] as u16;
                        ((red & 0xf8) << 8) | ((green & 0xfc) << 3) | (blue >> 3)
                    };
                    // The guest sprite blitter strides both planes by the
                    // rounded-up pitch (it advances by pitch-width per row),
                    // so rows must be stored pitch-strided, not tight-packed.
                    // The blend loop quantizes raw alpha bytes through a
                    // 5-bit level table, so the decoded alpha is handed over
                    // unchanged instead of a hard 0/255 threshold.
                    let index = y * pitch + x;
                    self.memory.w16(plane + index * 2, color);
                    self.memory.w8(alpha_plane + index, alpha);
                }
            }
        } else {
            // Keep alpha in the allocation tail to preserve opaque black pixels.
            // The guest-memory tail also survives save-state restoration.
            let mut alpha_mask = vec![0u8; alpha_bytes as usize];
            let mask = pixels + pixel_count * 2 + 8;
            self.memory.w32(mask - 8, IMAGE_ALPHA_BITS_TAG);
            self.memory.w32(mask - 4, !IMAGE_ALPHA_BITS_TAG);
            for y in 0..decoded.height {
                for x in 0..decoded.width {
                    let offset = ((y * decoded.width + x) * 4) as usize;
                    let red = decoded.data[offset] as u16;
                    let green = decoded.data[offset + 1] as u16;
                    let blue = decoded.data[offset + 2] as u16;
                    let alpha = decoded.data[offset + 3];
                    let color = if (native_png || raw_gif) && alpha == 0 {
                        0
                    } else {
                        ((red & 0xf8) << 8) | ((green & 0xfc) << 3) | (blue >> 3)
                    };
                    self.memory.w16(pixels + (y * pitch + x) * 2, color);
                    if alpha < 128 {
                        let index = (y * pitch + x) as usize;
                        alpha_mask[index / 8] |= 1 << (index % 8);
                    }
                }
            }
            self.memory.write_bytes(mask, &alpha_mask);
        }
        let header = self.image_header_len();
        let image = if output == 0 {
            self.allocate(header)
        } else {
            output
        };
        self.memory.w32(image, pixels);
        let (width, height) = (decoded.width, decoded.height);
        self.write_image_dims(image, width, height);
        let kind = self.image_kind_offset();
        let kind_byte = if firmware_alpha {
            IMAGE_ALPHA_BYTE_KIND
        } else {
            1
        };
        self.memory.w8(image + kind, kind_byte);
        image
    }

    fn draw_image_clip(&mut self, transparent: bool) {
        let destination = self.register(0);
        let source = self.register(1);
        let source_x = signed_coord(self.register(2));
        let source_y = signed_coord(self.register(3));
        let stack = self.register(reg::SP);
        let width = signed_coord(self.memory.r32(stack));
        let height = signed_coord(self.memory.r32(stack + 4));
        let destination_x = signed_coord(self.memory.r32(stack + 8));
        let destination_y = signed_coord(self.memory.r32(stack + 12));
        self.blit_image(
            destination,
            source,
            source_x,
            source_y,
            width,
            height,
            destination_x,
            destination_y,
            transparent,
        );
    }

    pub(crate) fn draw_image_at(&mut self, source: u32, x: i32, y: i32, transparent: bool) {
        let (width, height) = self.image_dims(source);
        self.blit_image(
            SCREEN_IMAGE_STRUCT,
            source,
            0,
            0,
            width,
            height,
            x,
            y,
            transparent,
        );
    }

    fn draw_image_packed(&mut self, transparent: bool) {
        let source = self.register(0);
        let source_start = self.register(1);
        let destination_start = self.register(2);
        let destination_end = self.register(3);
        let (source_x, source_y) = self.unpack_lcd_point(source_start);
        let (destination_x, destination_y) = self.unpack_lcd_point(destination_start);
        let (end_x, end_y) = self.unpack_lcd_point(destination_end);
        let width = end_x - destination_x + 1;
        let height = end_y - destination_y + 1;
        self.blit_image(
            SCREEN_IMAGE_STRUCT,
            source,
            source_x,
            source_y,
            width,
            height,
            destination_x,
            destination_y,
            transparent,
        );
    }

    fn draw_image_full_clip(&mut self, transparent: bool) {
        let source = self.register(0);
        let source_x = signed_coord(self.register(1));
        let source_y = signed_coord(self.register(2));
        let width = signed_coord(self.register(3));
        let stack = self.register(reg::SP);
        let height = signed_coord(self.memory.r32(stack));
        let destination_x = signed_coord(self.memory.r32(stack + 4));
        let destination_y = signed_coord(self.memory.r32(stack + 8));
        self.blit_image(
            SCREEN_IMAGE_STRUCT,
            source,
            source_x,
            source_y,
            width,
            height,
            destination_x,
            destination_y,
            transparent,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn blit_image(
        &mut self,
        mut destination: u32,
        source: u32,
        mut source_x: i32,
        mut source_y: i32,
        mut width: i32,
        mut height: i32,
        mut destination_x: i32,
        mut destination_y: i32,
        transparent: bool,
    ) {
        let source_pixels = self.memory.r32(source);
        let (source_width, source_height) = self.image_dims(source);
        let mut destination_pixels = self.memory.r32(destination);
        let (mut destination_width, mut destination_height) = self.image_dims(destination);
        if service_trace_enabled(4, 24)
            || service_trace_enabled(4, if transparent { 26 } else { 25 })
        {
            eprintln!(
                "draw image dst={destination:08X} src={source:08X} pixels={source_pixels:08X} size={source_width}x{source_height} clip={source_x},{source_y} {width}x{height} at={destination_x},{destination_y}"
            );
        }
        if destination == SCREEN_IMAGE_STRUCT {
            let row = (!transparent
                && source_x == 0
                && source_y == 0
                && destination_x == 0
                && source_height == 1
                && height == 1
                && width == source_width
                && width >= 176)
                .then_some((width, destination_y));
            self.observe_display_scanline(row);
        }
        if destination == SCREEN_IMAGE_STRUCT
            || destination_pixels == 0
            || destination_width <= 0
            || destination_height <= 0
            || destination_width > super::FRAME_HEIGHT as i32
            || destination_height > super::FRAME_HEIGHT as i32
        {
            destination = SCREEN_IMAGE_STRUCT;
            destination_pixels = SCREEN_IMAGE;
            destination_width = self.display_surface.width as i32;
            destination_height = self.display_surface.height as i32;
        }
        if source_pixels == 0
            || source_width <= 0
            || source_height <= 0
            || width <= 0
            || height <= 0
        {
            return;
        }

        clip_axis(
            &mut source_x,
            &mut width,
            &mut destination_x,
            source_width,
            destination_width,
        );
        clip_axis(
            &mut source_y,
            &mut height,
            &mut destination_y,
            source_height,
            destination_height,
        );
        if width <= 0 || height <= 0 {
            return;
        }
        if destination_pixels == SCREEN_IMAGE
            && source_height > 20
            && (width.saturating_mul(2) >= height
                || (source_x == 0 && width.saturating_mul(4) >= source_width))
        {
            self.observe_display_drawing(destination_x, destination_y, width, height);
        }
        let source_pitch = ((source_width + 3) & !3) as u32;
        let destination_pitch = ((destination_width + 3) & !3) as u32;
        let pixel_count = source_pitch.saturating_mul(source_height as u32);
        let kind = self.memory.r8(source + self.image_kind_offset());
        let firmware_alpha = kind == IMAGE_ALPHA_BYTE_KIND || kind == IMAGE_ALPHA_KIND_ALT;
        let name_bytes = image_codec_name_bytes();
        // Firmware-alpha images store both planes pitch-strided, matching the
        // guest sprite blitter's row advance (see create_image_from_bytes).
        let (source_base, source_stride, alpha_plane) = if firmware_alpha {
            (
                source_pixels + name_bytes,
                source_pitch,
                source_pixels + name_bytes + pixel_count * 2,
            )
        } else {
            (source_pixels, source_pitch, 0)
        };
        let mask_tag = source_pixels.saturating_add(pixel_count.saturating_mul(2));
        let mask_kind =
            if transparent && !firmware_alpha && self.memory.region(mask_tag, 8).is_some() {
                let tag = self.memory.r32(mask_tag);
                let bytes = match tag {
                    IMAGE_ALPHA_TAG => pixel_count,
                    IMAGE_ALPHA_BITS_TAG => pixel_count.div_ceil(8),
                    _ => 0,
                };
                if bytes != 0
                    && self.memory.r32(mask_tag + 4) == !tag
                    && self
                        .memory
                        .region(mask_tag, bytes.saturating_add(8) as usize)
                        .is_some()
                {
                    tag
                } else {
                    0
                }
            } else {
                0
            };
        for row in 0..height as u32 {
            for column in 0..width as u32 {
                let source_offset =
                    ((source_y as u32 + row) * source_stride + source_x as u32 + column) * 2;
                let color = self.memory.r16(source_base + source_offset);
                let pixel_index = source_offset / 2;
                let destination_offset = ((destination_y as u32 + row) * destination_pitch
                    + destination_x as u32
                    + column)
                    * 2;
                if firmware_alpha {
                    // Mirror the guest blend loop: 0 skips the pixel, 255
                    // copies it, anything between blends at the quantized
                    // 5-bit level the guest's lookup table produces.
                    let alpha = self.memory.r8(alpha_plane
                        + (source_y as u32 + row) * source_pitch
                        + source_x as u32
                        + column);
                    let blended = if !transparent || alpha == u8::MAX {
                        color
                    } else if alpha == 0 {
                        continue;
                    } else {
                        blend565_with_alpha(
                            self.memory.r16(destination_pixels + destination_offset),
                            color,
                            alpha,
                        )
                    };
                    self.memory
                        .w16(destination_pixels + destination_offset, blended);
                    continue;
                }
                let masked = match mask_kind {
                    IMAGE_ALPHA_TAG => self.memory.r8(mask_tag + 8 + pixel_index) != 0,
                    IMAGE_ALPHA_BITS_TAG => {
                        self.memory.r8(mask_tag + 8 + pixel_index / 8) & (1 << (pixel_index % 8))
                            != 0
                    }
                    _ => transparent && color == 0,
                };
                if !masked {
                    self.memory
                        .w16(destination_pixels + destination_offset, color);
                }
            }
        }
        let _ = destination;
    }

    fn draw_rect(&mut self, has_destination: bool, outline: bool) {
        let (destination, x, y, width) = if has_destination {
            (
                self.register(0),
                signed_coord(self.register(1)),
                signed_coord(self.register(2)),
                signed_coord(self.register(3)),
            )
        } else {
            (
                SCREEN_IMAGE_STRUCT,
                signed_coord(self.register(0)),
                signed_coord(self.register(1)),
                signed_coord(self.register(2)),
            )
        };
        let stack = self.register(reg::SP);
        let height = signed_coord(self.memory.r32(stack));
        let color = self.memory.r32(stack + 4) as u16;
        let mut pixels = self.memory.r32(destination);
        let (mut destination_width, mut destination_height) = self.image_dims(destination);
        if destination == SCREEN_IMAGE_STRUCT
            || pixels == 0
            || destination_width <= 0
            || destination_height <= 0
            || destination_width > super::FRAME_HEIGHT as i32
            || destination_height > super::FRAME_HEIGHT as i32
        {
            pixels = SCREEN_IMAGE;
            destination_width = self.display_surface.width as i32;
            destination_height = self.display_surface.height as i32;
        }
        self.paint_rect(
            x,
            y,
            width,
            height,
            color,
            outline,
            destination_width,
            destination_height,
            pixels,
        );
    }

    /// Draw a screen rectangle from the firmware's packed form: r0 and r1
    /// hold inclusive corner structures in guest byte order and r2 the color.
    /// Returns false when the registers do not carry packed coordinates so
    /// the caller falls back to the stack-based form.
    fn draw_packed_screen_rect(&mut self, outline: bool) -> bool {
        let first = self.register(0);
        let second = self.register(1);
        if (first | second) & 0xffff_0000 == 0 {
            return false;
        }
        let (x0, y0) = self.unpack_lcd_point(first);
        let (x1, y1) = self.unpack_lcd_point(second);
        // Data pointers share these registers; reject coordinate halves far
        // outside the screen so such calls keep their stack-form meaning.
        let horizontally_plausible = (-240..=480).contains(&x0) && (-240..=480).contains(&x1);
        let vertically_plausible = (-400..=800).contains(&y0) && (-400..=800).contains(&y1);
        if !horizontally_plausible || !vertically_plausible {
            return false;
        }
        let (x0, x1) = (x0.min(x1), x0.max(x1));
        let (y0, y1) = (y0.min(y1), y0.max(y1));
        let color = self.register(2) as u16;
        self.paint_rect(
            x0,
            y0,
            x1 - x0 + 1,
            y1 - y0 + 1,
            color,
            outline,
            self.display_surface.width as i32,
            self.display_surface.height as i32,
            SCREEN_IMAGE,
        );
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_rect(
        &mut self,
        mut x: i32,
        mut y: i32,
        mut width: i32,
        mut height: i32,
        color: u16,
        outline: bool,
        destination_width: i32,
        destination_height: i32,
        pixels: u32,
    ) {
        let (destination_width, destination_height) = if pixels == SCREEN_IMAGE {
            if !outline {
                self.observe_display_fill(x, y, width, height);
            }
            (
                self.display_surface.width as i32,
                self.display_surface.height as i32,
            )
        } else {
            (destination_width, destination_height)
        };
        let mut source_x = 0;
        let mut source_y = 0;
        clip_axis(
            &mut source_x,
            &mut width,
            &mut x,
            i32::MAX,
            destination_width,
        );
        clip_axis(
            &mut source_y,
            &mut height,
            &mut y,
            i32::MAX,
            destination_height,
        );
        if width <= 0 || height <= 0 {
            return;
        }
        let pitch = ((destination_width + 3) & !3) as u32;
        for row in 0..height {
            for column in 0..width {
                if outline && row != 0 && row != height - 1 && column != 0 && column != width - 1 {
                    continue;
                }
                let offset = ((y + row) as u32 * pitch + (x + column) as u32) * 2;
                self.memory.w16(pixels + offset, color);
            }
        }
    }

    fn draw_screen_line(&mut self, mut x: i32, mut y: i32, x1: i32, y1: i32, color: u16) {
        let dx = (x1 - x).abs();
        let dy = -(y1 - y).abs();
        let step_x = if x < x1 { 1 } else { -1 };
        let step_y = if y < y1 { 1 } else { -1 };
        let mut error = dx + dy;
        loop {
            self.fill_screen_rect(x, y, 1, 1, color);
            if x == x1 && y == y1 {
                break;
            }
            let twice = error * 2;
            if twice >= dy {
                error += dy;
                x += step_x;
            }
            if twice <= dx {
                error += dx;
                y += step_y;
            }
        }
    }

    fn lcd_text_bytes(&mut self, address: u32, wide: bool) -> Vec<u8> {
        if !wide {
            return self.read_c_bytes(address, 4096);
        }
        let mut units = Vec::new();
        if address != 0 {
            for offset in 0..2048 {
                let unit = self.memory.r16(address + offset * 2);
                if unit == 0 {
                    break;
                }
                units.push(unit);
            }
        }
        GBK.encode(&String::from_utf16_lossy(&units)).0.into_owned()
    }

    fn draw_lcd_text_rectangle(&mut self, wide: bool) {
        let bytes = self.lcd_text_bytes(self.register(0), wide);
        let (text, _, _) = GBK.decode(&bytes);
        let x = signed_coord(self.register(1));
        let y = signed_coord(self.register(2));
        let width = signed_coord(self.register(3)).max(0);
        let height = signed_coord(self.argument(4)).max(0);
        let color = self.argument(5) as u16;
        let mut lines = Vec::new();
        let mut line = String::new();
        let mut line_width = 0;
        let mut full_width = 0;
        for character in text.chars() {
            if character == '\r' {
                continue;
            }
            let glyph_width = unifont::get_glyph(character).map_or(16, |g| g.get_width() as i32);
            if character == '\n'
                || (width != 0 && line_width + glyph_width > width && !line.is_empty())
            {
                lines.push(std::mem::take(&mut line));
                line_width = 0;
            }
            if character != '\n' {
                full_width += glyph_width;
                line_width += glyph_width;
                line.push(character);
            }
        }
        if !line.is_empty() {
            lines.push(line);
        }
        let mut drawn = 0;
        for line in lines {
            if height != 0 && (drawn + 1) * 18 > height {
                break;
            }
            let encoded = GBK.encode(&line).0;
            self.draw_text_bytes(&encoded, x, y + drawn * 18, color);
            drawn += 1;
        }
        self.set_result(
            (drawn as u32) << 16 | full_width.min(if width == 0 { 0xffff } else { width }) as u32,
        );
    }

    fn draw_text_bytes(&mut self, bytes: &[u8], x: i32, y: i32, color: u16) {
        self.draw_text_bytes_on_image(SCREEN_IMAGE_STRUCT, bytes, x, y, color);
    }

    pub(crate) fn draw_text_bytes_on_image(
        &mut self,
        image: u32,
        bytes: &[u8],
        x: i32,
        y: i32,
        color: u16,
    ) {
        self.draw_text_bytes_with_height(image, bytes, x, y, color, 16);
    }

    fn draw_text_bytes_with_height(
        &mut self,
        image: u32,
        bytes: &[u8],
        x: i32,
        y: i32,
        color: u16,
        glyph_height: i32,
    ) {
        self.draw_text_bytes_clipped(image, bytes, x, y, color, glyph_height, None);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text_bytes_clipped(
        &mut self,
        image: u32,
        bytes: &[u8],
        x: i32,
        y: i32,
        color: u16,
        glyph_height: i32,
        clip: Option<(i32, i32, i32, i32)>,
    ) {
        let (text, _, _) = GBK.decode(bytes);
        // Text coordinates live in the presented display space: the firmware
        // renders the glyphs itself, so a landscape-packaged game issues them
        // in presentation coordinates, mapped back into the active LCD
        // surface pixel by pixel (identity without presentation rotation).
        let screen = image == 0 || image == SCREEN_IMAGE_STRUCT || image == SCREEN_IMAGE;
        let swaps = screen && self.effective_orientation().swaps_dimensions();
        let (pixels, width, height) = if screen {
            (
                SCREEN_IMAGE,
                self.display_surface.width as i32,
                self.display_surface.height as i32,
            )
        } else {
            let (width, height) = self.image_dims(image);
            (self.memory.r32(image), width, height)
        };
        let (display_width, display_height) = if swaps {
            (height, width)
        } else {
            (width, height)
        };
        if pixels == 0 {
            return;
        }
        let orientation = self.effective_orientation();
        let mut pen_x = x;
        for character in text.chars() {
            let Some(glyph) = unifont::get_glyph(character) else {
                pen_x += 16;
                continue;
            };
            for glyph_y in 0..glyph_height {
                let display_y = y + glyph_y;
                if !(0..display_height).contains(&display_y) {
                    continue;
                }
                for glyph_x in 0..glyph.get_width() as i32 {
                    let display_x = pen_x + glyph_x;
                    if clip.is_some_and(|(cx, cy, cw, ch)| {
                        display_x < cx
                            || display_x >= cx + cw
                            || display_y < cy
                            || display_y >= cy + ch
                    }) {
                        continue;
                    }
                    if (0..display_width).contains(&display_x)
                        && glyph.get_pixel(glyph_x as usize, (glyph_y * 16 / glyph_height) as usize)
                    {
                        let (screen_x, screen_y) = if swaps {
                            self.display_surface
                                .unrotate(orientation, display_x, display_y)
                        } else {
                            (display_x, display_y)
                        };
                        let offset =
                            (screen_y as u32 * ((width as u32 + 3) & !3) + screen_x as u32) * 2;
                        self.memory.w16(pixels + offset, color);
                    }
                }
            }
            pen_x += glyph.get_width() as i32;
        }
    }

    pub(crate) fn handle_game_lcd_service(&mut self, index: u32) {
        match index {
            0 => {
                let image = self.create_image_from_stream(self.register(0), 0);
                self.set_result(image);
            }
            10 => {
                // IMG_DrawChar: some engine builds render text one character
                // at a time into a dedicated glyph-cell image and blit the
                // cell onto the screen themselves afterwards.  僵尸先生(新品)
                // V10 (issue #89) clears the cell with a memset after every
                // call, so this is a one-shot render of the requested bytes
                // at the cell origin; returning zero made the guest skip the
                // blit and every text page stayed a blank panel.  These
                // pages run in half-width mode (the game measures lines at
                // the 8px font cell width and advances one cell per glyph),
                // so squeeze each glyph into the left half of the cell — a
                // full-width render overlaps every neighbouring character.
                let image = self.register(0);
                let mut rendered = false;
                if image != 0 {
                    let (width, height) = self.image_dims(image);
                    let pixels = self.memory.r32(image);
                    if pixels != 0 && width > 0 && width <= 64 && height > 0 && height <= 64 {
                        let mut bytes = self.read_c_bytes(self.register(1), 64);
                        let length = self.register(2) as usize;
                        bytes.truncate(length.min(bytes.len()));
                        let color = self.memory.r32(self.register(reg::SP) + 4) as u16;
                        let (text, _, _) = GBK.decode(&bytes);
                        let pitch = ((width as u32 + 3) & !3) as i32;
                        let mut pen_x = 0i32;
                        for character in text.chars() {
                            let mut advance = (width / 2).max(1);
                            if let Some(glyph) = unifont::get_glyph(character) {
                                let draw_width = (glyph.get_width() as i32 / 2).max(1);
                                advance = advance.min(draw_width);
                                for glyph_y in 0..height.min(16) {
                                    for cell_x in 0..draw_width {
                                        let source_x =
                                            cell_x * glyph.get_width() as i32 / draw_width;
                                        if !glyph.get_pixel(source_x as usize, glyph_y as usize) {
                                            continue;
                                        }
                                        let x = pen_x + cell_x;
                                        if (0..width).contains(&x) {
                                            let offset = (glyph_y * pitch + x) * 2;
                                            self.memory.w16(pixels + offset as u32, color);
                                        }
                                    }
                                }
                            }
                            pen_x += advance;
                        }
                        rendered = true;
                    }
                }
                self.set_result(u32::from(rendered));
            }
            1 | 2 => {
                let stack = self.register(reg::SP);
                let height = signed_coord(self.memory.r32(stack));
                let x = signed_coord(self.memory.r32(stack + 4));
                let y = signed_coord(self.memory.r32(stack + 8));
                self.legacy_clipped_blit(
                    SCREEN_IMAGE_STRUCT,
                    self.register(0),
                    signed_coord(self.register(1)),
                    signed_coord(self.register(2)),
                    signed_coord(self.register(3)),
                    height,
                    x,
                    y,
                    index == 2,
                );
                self.set_result(0);
            }
            3 => {
                self.draw_image_at(self.register(0), 0, 0, false);
                self.set_result(0);
            }
            9 => {
                let rgb = self.memory.r32(self.register(reg::SP));
                let color =
                    (((rgb >> 19) & 31) << 11) | (((rgb >> 10) & 63) << 5) | ((rgb >> 3) & 31);
                let length = signed_coord(self.register(1));
                let mut bytes = self.read_c_bytes(self.register(0), 4096);
                if length >= 0 {
                    bytes.truncate(length as usize);
                }
                self.draw_text_bytes(
                    &bytes,
                    signed_coord(self.register(2)),
                    signed_coord(self.register(3)),
                    color as u16,
                );
                self.set_result(0);
            }
            13 | 14 => {
                let offset = if index == 13 { 6 } else { 4 };
                let size = self.memory.r16(self.register(0) + offset) as u32;
                self.set_result(size);
            }
            12 => {
                self.observe_display_rect(
                    signed_coord(self.register(0)),
                    signed_coord(self.register(1)),
                    signed_coord(self.register(2)),
                    signed_coord(self.register(3)),
                );
                for offset in 0..4 {
                    self.memory.w16(
                        SCREEN_IMAGE_STRUCT + 12 + offset * 2,
                        self.register(offset as u8) as u16,
                    );
                }
                self.set_result(0);
            }
            21 => {
                let output = self.register(0);
                if output != 0 {
                    for offset in 0..4 {
                        let value = self.memory.r16(SCREEN_IMAGE_STRUCT + 12 + offset * 2);
                        self.memory.w16(output + offset * 2, value);
                    }
                }
                self.set_result(output);
            }
            23..=26 => self.set_result(if index <= 24 { 8 } else { 16 }),
            27 | 28 => {
                let stack = self.register(reg::SP);
                let width = signed_coord(self.memory.r32(stack));
                let height = signed_coord(self.memory.r32(stack + 4));
                let x = signed_coord(self.memory.r32(stack + 8));
                let y = signed_coord(self.memory.r32(stack + 12));
                self.legacy_clipped_blit(
                    self.register(0),
                    self.register(1),
                    signed_coord(self.register(2)),
                    signed_coord(self.register(3)),
                    width,
                    height,
                    x,
                    y,
                    index == 28,
                );
                self.set_result(0);
            }
            32 => self.set_result(SCREEN_IMAGE),
            11 => {
                let image = self.register(0);
                if image != 0 {
                    // This slot is the image destructor. Guests release a
                    // picture library by clearing every image header here and
                    // only then freeing the header slots themselves, so the
                    // pixel allocation an image owns must be reclaimed before
                    // the header is zeroed; clearing alone leaked every
                    // decoded picture until the heap pool ran out (钻石迷情3
                    // re-entered a mode with all decodes failing and a black
                    // screen).
                    let pixels = self.memory.r32(image);
                    if pixels != 0 {
                        self.deallocate(pixels);
                    }
                    for offset in (0..12).step_by(4) {
                        self.memory.w32(image + offset, 0);
                    }
                }
                self.set_result(0);
            }
            20 => {
                let result = self.decode_resource_stream(self.register(0));
                self.set_result(result);
            }
            // F_12 InitTextBox is the same builder as the gameold method
            // slot (F_0 0x11c).  Returning zero left callers holding a
            // NULL text box whose next method load jumped through NULL.
            33 => {
                let stub = Self::method_stub_address(METHOD_KIND_GAMEOLD, 0x011c) & !1;
                self.handle_method_stub(stub);
            }
            39 => {
                // Menu-label builder: the caller formats the label into the
                // object's text buffer (+8) and hands us the header, whose two
                // word slots are the object's method table.  They were left
                // null, so the redraw loop's `ldr r7, [obj, #4]; bx r7` jumped
                // to 0 on the first item.
                let object = self.register(0);
                if object != 0 {
                    for offset in (0..8u32).step_by(4) {
                        self.memory.w32(
                            object + offset,
                            Self::method_stub_address(METHOD_KIND_AUTO, offset),
                        );
                    }
                }
                self.set_result(object);
            }
            _ => self.set_result(0),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn legacy_clipped_blit(
        &mut self,
        destination: u32,
        source: u32,
        sx: i32,
        sy: i32,
        width: i32,
        height: i32,
        x: i32,
        y: i32,
        alpha: bool,
    ) {
        // Store the clip in the reserved screen descriptor bytes so memory snapshots preserve it.
        let cx = self.memory.r16(SCREEN_IMAGE_STRUCT + 12) as i16 as i32;
        let cy = self.memory.r16(SCREEN_IMAGE_STRUCT + 14) as i16 as i32;
        let cw = self.memory.r16(SCREEN_IMAGE_STRUCT + 16) as i16 as i32;
        let ch = self.memory.r16(SCREEN_IMAGE_STRUCT + 18) as i16 as i32;
        let left = x.max(cx);
        let top = y.max(cy);
        let right = (x + width).min(cx + cw);
        let bottom = (y + height).min(cy + ch);
        if right > left && bottom > top {
            self.blit_image(
                destination,
                source,
                sx + left - x,
                sy + top - y,
                right - left,
                bottom - top,
                left,
                top,
                alpha,
            );
        }
    }

    pub(crate) fn decode_resource_stream(&mut self, source: u32) -> u32 {
        if source == 0 {
            return 0;
        }
        let compressed_size = u32::from_be_bytes([
            self.memory.r8(source + 1),
            self.memory.r8(source + 2),
            self.memory.r8(source + 3),
            self.memory.r8(source + 4),
        ]);
        let output_size = u32::from_be_bytes([
            self.memory.r8(source + 5),
            self.memory.r8(source + 6),
            self.memory.r8(source + 7),
            self.memory.r8(source + 8),
        ]) & 0x7fff_ffff;
        if service_trace_enabled(16, 20) {
            let name = self
                .resource_data
                .iter()
                .position(|pointer| *pointer == source)
                .map(|index| self.resources[index].name.as_str())
                .unwrap_or("<unknown>");
            eprintln!(
                "decode stream source={source:08X} name={name:?} compressed={compressed_size} output={output_size}"
            );
        }
        if compressed_size == 0 || output_size == 0 || output_size > HEAP_SIZE as u32 {
            return 0;
        }
        let output = self.allocate(output_size);
        if output == 0 {
            return 0;
        }
        let mut source_offset = 0u32;
        let mut output_offset = 0u32;
        while source_offset < compressed_size && output_offset < output_size {
            let command = self.memory.r8(source + 9 + source_offset);
            if command & 0x80 != 0 {
                let count = (command & 0x7f) as u32;
                if count == 0 || source_offset + 1 + count > compressed_size {
                    break;
                }
                let count = count.min(output_size - output_offset);
                for index in 0..count {
                    let byte = self.memory.r8(source + 10 + source_offset + index);
                    self.memory.w8(output + output_offset + index, byte);
                }
                source_offset += count + 1;
                output_offset += count;
            } else {
                if source_offset + 1 >= compressed_size {
                    break;
                }
                let count = (command >> 1) as u32;
                let distance = (((command as u32) << 8) & 0x1ff)
                    | self.memory.r8(source + 10 + source_offset) as u32;
                if count == 0 || distance == 0 || distance > output_offset {
                    break;
                }
                let count = count.min(output_size - output_offset);
                for index in 0..count {
                    let byte = self.memory.r8(output + output_offset - distance + index);
                    self.memory.w8(output + output_offset + index, byte);
                }
                source_offset += 2;
                output_offset += count;
            }
        }
        if service_trace_enabled(16, 20) {
            eprintln!("decode stream wrote={output_offset}");
        }
        if output_offset == 0 {
            0
        } else {
            output
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::ImageEncoder;

    #[test]
    fn decoded_alpha_preserves_opaque_colors_and_survives_save_load() {
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(
                &[255, 255, 255, 0, 0, 0, 0, 255, 255, 0, 0, 255],
                3,
                1,
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        for wide in [false, true] {
            for big_endian in [false, true] {
                let mut machine = CoolbarMachine::new_blank_for_tests();
                machine.wide_images = wide;
                let mut memory = super::super::memory::MachineMemory::new(big_endian);
                memory.regions = std::mem::take(&mut machine.memory.regions);
                machine.memory = memory;
                machine.initialize_screen();
                let image = machine.create_image_from_bytes(&png, "alpha test", 0, false);
                assert_ne!(image, 0);
                let mut state = vec![0; crate::save_state::SERIALIZED_SIZE];
                crate::save_state::encode_machine(&machine, 123, &mut state).unwrap();
                let mut restored = crate::save_state::decode_machine(&state, 123).unwrap();
                for transparent in [false, true] {
                    restored.fill_screen_rect(0, 0, 3, 1, 0x07e0);
                    restored.blit_image(SCREEN_IMAGE_STRUCT, image, 0, 0, 3, 1, 0, 0, transparent);
                    let pixels = restored.frame_pixels();
                    assert_eq!(
                        &pixels[..3],
                        if transparent {
                            &[0x00ff00, 0x000000, 0xff0000]
                        } else {
                            &[0xffffff, 0x000000, 0xff0000]
                        }
                    );
                }
                restored.fill_screen_rect(0, 0, 2, 1, 0x07e0);
                restored.blit_image(SCREEN_IMAGE_STRUCT, image, 0, 0, 3, 1, -1, 0, true);
                assert_eq!(&restored.frame_pixels()[..2], &[0x000000, 0xff0000]);
            }
        }
    }

    #[test]
    fn firmware_png_transparency_survives_guest_rgb565_copies() {
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(
                &[255, 255, 255, 0, 255, 0, 0, 255, 0, 255, 0, 255],
                3,
                1,
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        let mut resource = vec![3];
        resource.extend_from_slice(&(png.len() as u32).to_be_bytes());
        resource.extend_from_slice(&3u16.to_be_bytes());
        resource.extend_from_slice(&1u16.to_be_bytes());
        resource.extend_from_slice(&png);
        for wide in [false, true] {
            for big_endian in [false, true] {
                let mut machine = CoolbarMachine::new_blank_for_tests();
                machine.wide_images = wide;
                let mut memory = super::super::memory::MachineMemory::new(big_endian);
                memory.regions = std::mem::take(&mut machine.memory.regions);
                machine.memory = memory;
                machine.initialize_screen();
                let source = machine.create_image_from_bytes(&resource, "firmware PNG", 0, false);
                let source_pixels = machine.memory.r32(source);
                let plane = source_pixels + image_codec_name_bytes();
                assert_eq!(machine.memory.r16(plane), 0);
                let mut state = vec![0; crate::save_state::SERIALIZED_SIZE];
                crate::save_state::encode_machine(&machine, 123, &mut state).unwrap();
                let mut restored = crate::save_state::decode_machine(&state, 123).unwrap();
                let mirrored = restored.allocate(24);
                let pixels = restored.allocate(8);
                restored.memory.w32(mirrored, pixels);
                restored.write_image_dims(mirrored, 3, 1);
                // Native transforms copy only RGB565 words, not host mask metadata.
                for x in 0..3 {
                    let color = restored.memory.r16(plane + (2 - x) * 2);
                    restored.memory.w16(pixels + x * 2, color);
                }
                restored.fill_screen_rect(0, 0, 3, 1, 0x001f);
                restored.blit_image(SCREEN_IMAGE_STRUCT, mirrored, 0, 0, 3, 1, 0, 0, true);
                assert_eq!(
                    &restored.frame_pixels()[..3],
                    &[0x00ff00, 0xff0000, 0x0000ff]
                );
            }
        }
    }
}

/// Blend an RGB565 source over a destination at an 8-bit alpha, mirroring the
/// guest sprite blitter: the alpha is quantized to the 5-bit level its lookup
/// table produces (level = round(alpha * 32 / 255)) and the packed green / red
/// -blue halves are interpolated independently before being recombined.
fn blend565_with_alpha(destination: u16, source: u16, alpha: u8) -> u16 {
    let level = (u32::from(alpha) * 32 + 128) >> 8;
    if level == 0 {
        return destination;
    }
    if level >= 32 {
        return source;
    }
    let green_mask = 0x07e0u32;
    let red_blue_mask = 0xf81fu32;
    let destination_packed =
        ((u32::from(destination) & green_mask) << 16) | (u32::from(destination) & red_blue_mask);
    let source_packed =
        ((u32::from(source) & green_mask) << 16) | (u32::from(source) & red_blue_mask);
    let combined = (32 - level) * destination_packed + level * source_packed;
    let green = (combined >> 21) & green_mask;
    let red_blue = (combined >> 5) & red_blue_mask;
    (green | red_blue) as u16
}

#[cfg(test)]
mod rendering_tests {
    use super::*;
    use armv4t_emu::Mode;

    #[test]
    fn fixed_picture_library_blits_respect_the_lcd_clip() {
        for wide in [false, true] {
            let mut machine = CoolbarMachine::new_blank_for_tests();
            let mut memory = super::super::memory::MachineMemory::new(true);
            memory.regions = std::mem::take(&mut machine.memory.regions);
            machine.memory = memory;
            machine.executable.big_endian = true;
            machine.executable.preferred_code_address = 0x043e_0000;
            machine.executable.code_image_size = machine.executable.code_size as u32 + 4;
            machine.wide_images = wide;
            machine.initialize_screen();
            let library = machine.allocate(0x54);
            let images = machine.allocate(4);
            let image = machine.allocate(32);
            let pixels = machine.allocate(64);
            machine.memory.w32(image, pixels);
            machine.write_image_dims(image, 6, 4);
            for y in 0..4 {
                for x in 0..6 {
                    let color = if (x, y) == (2, 1) {
                        0
                    } else {
                        0x100 + y * 6 + x
                    };
                    machine.memory.w16(pixels + (y * 8 + x) * 2, color as u16);
                }
            }
            machine.memory.w16(library + 8, 1);
            machine.memory.w32(library + 16, images);
            machine.memory.w16(library + 20, 1);
            machine.memory.w32(images, image);
            let stack = machine.allocate(24);
            machine.cpu.reg_set(Mode::User, reg::SP, stack);
            for offset in [0x30, 0x34, 0x38, 0x3c, 0x40] {
                let (cx, cy, x, y) = if offset == 0x30 {
                    (1, 1, 0, 0)
                } else {
                    (10, 20, 9, 19)
                };
                for (r, value) in [cx, cy, 2, 2].into_iter().enumerate() {
                    machine.cpu.reg_set(Mode::User, r as u8, value);
                }
                machine.handle_game_service(14);
                for y in 0..26 {
                    for x in 0..18 {
                        machine.memory.w16(SCREEN_IMAGE + (y * 240 + x) * 2, 0x5a5a);
                    }
                }
                for (r, value) in [library, 0, x, y].into_iter().enumerate() {
                    machine.cpu.reg_set(Mode::User, r as u8, value);
                }
                for (i, value) in [1, 0, 4, 3].into_iter().enumerate() {
                    machine.memory.w32(stack + i as u32 * 4, value);
                }
                machine.handle_fixed_gameold_object_service((offset - 0x18) / 4);
                for y in 0..26 {
                    for x in 0..18 {
                        let mut expected = 0x5a5a;
                        if (cx..cx + 2).contains(&x) && (cy..cy + 2).contains(&y) {
                            let sx = x - cx + 1 + u32::from(offset >= 0x3c);
                            let sy = y - cy + 1;
                            let color = machine.memory.r16(pixels + (sy * 8 + sx) * 2);
                            if color != 0 || !matches!(offset, 0x38 | 0x40) {
                                expected = color;
                            }
                        }
                        assert_eq!(
                            machine.memory.r16(SCREEN_IMAGE + (y * 240 + x) * 2),
                            expected,
                            "wide={wide} offset={offset:x} pixel={x},{y}"
                        );
                    }
                }
            }
            for (r, value) in [11, 20, 1, 1].into_iter().enumerate() {
                machine.cpu.reg_set(Mode::User, r as u8, value);
            }
            machine.handle_game_service(14);
            for (r, value) in [library, 0, 25, 1].into_iter().enumerate() {
                machine.cpu.reg_set(Mode::User, r as u8, value);
            }
            for (i, value) in [1, 10, 20, 0].into_iter().enumerate() {
                machine.memory.w32(stack + i as u32 * 4, value);
            }
            machine.handle_fixed_gameold_object_service(11);
            assert_eq!(
                machine.memory.r16(SCREEN_IMAGE + (20 * 240 + 11) * 2),
                0x105
            );
            assert_eq!(
                machine.memory.r16(SCREEN_IMAGE + (20 * 240 + 10) * 2),
                0x5a5a
            );
            assert_eq!(
                machine.memory.r16(SCREEN_IMAGE + (20 * 240 + 12) * 2),
                0x5a5a
            );

            for (r, value) in [10, 20, 0, 2].into_iter().enumerate() {
                machine.cpu.reg_set(Mode::User, r as u8, value);
            }
            machine.handle_game_service(14);
            for (r, value) in [library, 0, 9, 19].into_iter().enumerate() {
                machine.cpu.reg_set(Mode::User, r as u8, value);
            }
            machine.handle_fixed_gameold_object_service(7);
            assert_eq!(
                machine.memory.r16(SCREEN_IMAGE + (20 * 240 + 11) * 2),
                0x105
            );

            let target = machine.allocate(32);
            let target_pixels = machine.allocate(64);
            machine.memory.w32(target, target_pixels);
            machine.write_image_dims(target, 6, 4);
            machine.memory.w32(library + 4, target);
            for (r, value) in [library, 0, 0, 0].into_iter().enumerate() {
                machine.cpu.reg_set(Mode::User, r as u8, value);
            }
            machine.handle_fixed_gameold_object_service(7);
            for y in 0..4 {
                for x in 0..6 {
                    assert_eq!(
                        machine.memory.r16(target_pixels + (y * 8 + x) * 2),
                        machine.memory.r16(pixels + (y * 8 + x) * 2)
                    );
                }
            }
        }
    }

    #[test]
    fn picture_library_numbers_use_stack_geometry_and_selected_target() {
        for big_endian in [false, true] {
            for wide in [false, true] {
                let mut machine = CoolbarMachine::new_blank_for_tests();
                let mut memory = super::super::memory::MachineMemory::new(big_endian);
                memory.regions = std::mem::take(&mut machine.memory.regions);
                machine.memory = memory;
                machine.wide_images = wide;
                machine.initialize_screen();
                let library = machine.allocate(0x54);
                let images = machine.allocate(4);
                let image = machine.allocate(32);
                let glyphs = machine.allocate(96);
                machine.memory.w32(image, glyphs);
                machine.write_image_dims(image, 22, 2);
                for row in 0..2 {
                    for glyph in 0..11 {
                        machine
                            .memory
                            .w16(glyphs + (row * 24 + glyph * 2) * 2, 0x1200 + glyph as u16);
                    }
                }
                let target = machine.allocate(32);
                let pixels = machine.allocate(640);
                machine.memory.w32(target, pixels);
                machine.write_image_dims(target, 80, 4);
                machine.memory.w32(library + 4, target);
                machine.memory.w16(library + 8, 1);
                machine.memory.w32(library + 16, images);
                machine.memory.w16(library + 20, 1);
                machine.memory.w32(images, image);
                let stack = machine.allocate(20);
                machine.cpu.reg_set(Mode::User, reg::SP, stack);
                for (number, alignment, x) in [
                    (0i32, 0, 40),
                    (12, 1, 40),
                    (-12, 2, 40),
                    (i32::MIN, 0, 40),
                    (12, 0, -1),
                ] {
                    for pixel in 0..320 {
                        machine.memory.w16(pixels + pixel * 2, 0x7bef);
                    }
                    for (index, value) in [library, 0, number as u32, 2].into_iter().enumerate() {
                        machine.cpu.reg_set(Mode::User, index as u8, value);
                    }
                    for (index, value) in [2, x as u32, 1, alignment, 0xdeadbeef]
                        .into_iter()
                        .enumerate()
                    {
                        machine.memory.w32(stack + index as u32 * 4, value);
                    }
                    for register in 4..8 {
                        machine.cpu.reg_set(Mode::User, register, 0xdeadbeef);
                    }
                    machine.handle_fixed_gameold_object_service(11);
                    let text = number.to_string();
                    let total = text.len() as i32 * 2;
                    let left = x - match alignment {
                        1 => total / 2,
                        2 => total,
                        _ => 0,
                    };
                    let mut expected = vec![0x7bef; 320];
                    for (index, digit) in text.bytes().enumerate() {
                        let column = left + index as i32 * 2;
                        if (0..80).contains(&column) {
                            let glyph = if digit == b'-' { 10 } else { digit - b'0' };
                            for row in 1..3 {
                                expected[row * 80 + column as usize] = 0x1200 + u16::from(glyph);
                            }
                        }
                    }
                    let actual: Vec<_> = (0..320)
                        .map(|pixel| machine.memory.r16(pixels + pixel * 2))
                        .collect();
                    assert_eq!(
                        actual, expected,
                        "number={number} alignment={alignment} wide={wide} big_endian={big_endian}"
                    );
                    assert_eq!(machine.memory.r16(SCREEN_IMAGE), 0);
                    assert_eq!(machine.memory.r16(library + 20), 1);
                    assert_eq!(machine.register(reg::SP), stack);
                }
            }
        }
    }

    #[test]
    fn closing_an_overlay_resumes_without_repeating_initialization() {
        let mut machine = CoolbarMachine::new_blank_for_tests();
        machine.initialize_screen();
        machine.state = super::super::MachineState::Ready;
        machine.cpu.reg_set(Mode::User, reg::CPSR, 0x10);
        let object = machine.allocate(64);
        let screen = object + 24;
        let init = machine.allocate(10);
        for (i, word) in [0x6901, 0x3101, 0x6101, 0x2000, 0x4770]
            .into_iter()
            .enumerate()
        {
            machine.memory.w16(init + i as u32 * 2, word);
        }
        machine.memory.w32(screen, init | 1);
        machine.pending_screen = screen;
        machine.screen_stack.push(screen);
        machine.run_frame(100).unwrap();
        let overlay = machine.allocate(64) + 24;
        machine.cpu.reg_set(Mode::User, 0, overlay);
        machine.handle_screen_service(4);
        machine.run_frame(100).unwrap();
        machine.cpu.reg_set(Mode::User, 0, overlay);
        machine.handle_screen_service(6);
        machine.run_frame(100).unwrap();
        assert_eq!(machine.memory.r32(object + 16), 1);
    }

    #[test]
    fn background_extent_detection_keeps_partial_tiles_and_ignores_glyph_strips() {
        for (tile_width, tile_height) in [(24, 24), (66, 133)] {
            let mut machine = CoolbarMachine::new_blank_for_tests();
            machine.initialize_screen();
            let image = machine.allocate(32);
            let pixels = machine.allocate(((tile_width + 3) & !3) * tile_height * 2);
            machine.memory.w32(image, pixels);
            machine.write_image_dims(image, tile_width, tile_height);
            for y in (0..220).step_by(tile_height as usize) {
                for x in (0..176).step_by(tile_width as usize) {
                    machine.blit_image(
                        SCREEN_IMAGE_STRUCT,
                        image,
                        0,
                        0,
                        (tile_width as i32).min(176 - x),
                        (tile_height as i32).min(220 - y),
                        x,
                        y,
                        false,
                    );
                }
            }
            machine.blit_image(
                SCREEN_IMAGE_STRUCT,
                image,
                0,
                0,
                4,
                tile_height as i32,
                15,
                126,
                true,
            );
            let glyph = machine.allocate(32);
            machine.memory.w32(glyph, pixels);
            machine.write_image_dims(glyph, 32, 18);
            machine.blit_image(SCREEN_IMAGE_STRUCT, glyph, 0, 0, 30, 18, 138, 304, true);
            machine.frame_count = 3;
            machine.finish_display_discovery();
            assert_eq!(machine.framebuffer_size(), (176, 220));
        }
    }

    #[test]
    fn packed_lcd_coordinates_follow_guest_byte_order() {
        for big_endian in [false, true] {
            let mut machine = CoolbarMachine::new_blank_for_tests();
            let mut memory = super::super::memory::MachineMemory::new(big_endian);
            memory.regions = std::mem::take(&mut machine.memory.regions);
            machine.memory = memory;
            machine.initialize_screen();
            let pack = |x: u32, y: u32| if big_endian { x << 16 | y } else { y << 16 | x };
            for (i, value) in [0, pack(175, 219), 0x07e0].into_iter().enumerate() {
                machine.set_user_register(i as u8, value);
            }
            machine.handle_lcd_service(18);
            assert_eq!(machine.framebuffer_size(), (176, 220));
            assert_eq!(
                machine.memory.r16(SCREEN_IMAGE + (219 * 176 + 175) * 2),
                0x07e0
            );
            for (i, value) in [pack(7, 20), pack(9, 20), 0xf800].into_iter().enumerate() {
                machine.set_user_register(i as u8, value);
            }
            machine.handle_lcd_service(15);
            assert_eq!(
                machine.memory.r16(SCREEN_IMAGE + (20 * 176 + 9) * 2),
                0xf800
            );
            for (i, value) in [pack(8, 20), pack(7, 19), pack(9, 21)]
                .into_iter()
                .enumerate()
            {
                machine.set_user_register(i as u8, value);
            }
            machine.handle_lcd_service(40);
            assert_eq!(machine.register(0), 1);
            let image = machine.allocate(32);
            let pixels = machine.allocate(32);
            machine.memory.w32(image, pixels);
            machine.write_image_dims(image, 4, 4);
            machine.memory.w16(pixels + (2 * 4 + 1) * 2, 0x001f);
            for (i, value) in [image, pack(1, 2), pack(30, 40), pack(30, 40)]
                .into_iter()
                .enumerate()
            {
                machine.set_user_register(i as u8, value);
            }
            machine.handle_lcd_service(29);
            assert_eq!(
                machine.memory.r16(SCREEN_IMAGE + (40 * 176 + 30) * 2),
                0x001f
            );
        }
    }

    #[test]
    fn lcd_scalar_and_packed_lines_draw_inclusive_clipped_endpoints() {
        let mut machine = CoolbarMachine::new_blank_for_tests();
        machine.initialize_screen();
        let stack = super::super::STACK_BASE + 0x100;
        machine.cpu.reg_set(Mode::User, reg::SP, stack);
        machine.memory.w32(stack, 0xf800);
        for (i, value) in [85, 110, 91, 110].into_iter().enumerate() {
            machine.cpu.reg_set(Mode::User, i as u8, value);
        }
        machine.handle_lcd_service(14);
        for x in 85..=91 {
            assert_eq!(
                machine.memory.r16(SCREEN_IMAGE + (110 * 240 + x) * 2),
                0xf800
            );
        }
        for (i, value) in [0x0001_fffe, 0x0001_0002, 0x07e0].into_iter().enumerate() {
            machine.cpu.reg_set(Mode::User, i as u8, value);
        }
        machine.handle_lcd_service(15);
        for x in 0..=2 {
            assert_eq!(machine.memory.r16(SCREEN_IMAGE + (240 + x) * 2), 0x07e0);
        }
        assert_eq!(machine.memory.r16(SCREEN_IMAGE + (240 + 3) * 2), 0);
    }

    #[test]
    fn lcd_draw_string_accepts_the_raw_screen_buffer_alias() {
        let mut machine = CoolbarMachine::new_blank_for_tests();
        machine.initialize_screen();
        let text = machine.allocate(4);
        machine.memory.write_bytes(text, b"A\0");
        let stack = super::super::STACK_BASE + 0x100;
        machine.cpu.reg_set(Mode::User, reg::SP, stack);
        machine.memory.w32(stack, 0xf800);
        for (i, value) in [SCREEN_IMAGE, text, 10, 20].into_iter().enumerate() {
            machine.cpu.reg_set(Mode::User, i as u8, value);
        }
        machine.handle_lcd_service(10);
        assert!(machine.frame_pixels().contains(&0xff0000));
        machine.fill_screen_rect(0, 0, 240, 400, 0);
        machine.latched_text_origin = (10, 20);
        let context = machine.allocate(24);
        for (i, value) in [context, text, 0, 0].into_iter().enumerate() {
            machine.cpu.reg_set(Mode::User, i as u8, value);
        }
        machine.handle_lcd_service(10);
        assert!(machine.frame_pixels().contains(&0xff0000));
    }

    #[test]
    fn lcd_text_uses_valid_offscreen_images_instead_of_a_stale_screen_origin() {
        for wide in [false, true] {
            for big_endian in [false, true] {
                let mut machine = CoolbarMachine::new_blank_for_tests();
                machine.wide_images = wide;
                let mut memory = super::super::memory::MachineMemory::new(big_endian);
                memory.regions = std::mem::take(&mut machine.memory.regions);
                machine.memory = memory;
                machine.initialize_screen();
                let image = machine.allocate(24);
                let pixels = machine.allocate(16 * 16 * 2);
                machine.memory.w32(image, pixels);
                machine.write_image_dims(image, 16, 16);
                let text = machine.allocate(4);
                machine.memory.write_bytes(text, b"A\0");
                let stack = super::super::STACK_BASE + 0x100;
                machine.cpu.reg_set(Mode::User, reg::SP, stack);
                machine.memory.w32(stack, 0xf800);
                machine.latched_text_origin = (3312, 100);
                for (i, value) in [image, text, 0, 0].into_iter().enumerate() {
                    machine.cpu.reg_set(Mode::User, i as u8, value);
                }
                machine.handle_lcd_service(10);
                assert!(machine.frame_pixels().iter().all(|&pixel| pixel == 0));
                let colors: Vec<u16> = (0..16 * 16)
                    .map(|i| machine.memory.r16(pixels + i * 2))
                    .collect();
                assert!(
                    colors.contains(&0xf800),
                    "The glyph must use the promoted stack color in either guest byte order"
                );
                machine.blit_image(SCREEN_IMAGE_STRUCT, image, 0, 0, 16, 16, 20, 30, true);
                assert!(machine.frame_pixels().contains(&0xff0000));
            }
        }
    }

    #[test]
    fn screen_logic_propagates_until_an_overlay_consumes_the_event() {
        for consumed in [0, 1] {
            let mut machine = CoolbarMachine::new_blank_for_tests();
            machine.initialize_screen();
            machine.state = super::super::MachineState::Ready;
            machine.cpu.reg_set(Mode::User, reg::CPSR, 0x10);
            let object = machine.allocate(64);
            let screen = object + 24;
            let callback = machine.allocate(8);
            for (i, word) in [0x212a, 0x6101, 0x2001, 0x4770].into_iter().enumerate() {
                machine.memory.w16(callback + i as u32 * 2, word);
            }
            machine.memory.w32(screen + 8, callback | 1);
            let overlay = machine.allocate(64) + 24;
            let overlay_callback = machine.allocate(4);
            machine.memory.w16(overlay_callback, 0x2000 | consumed);
            machine.memory.w16(overlay_callback + 2, 0x4770);
            machine.memory.w32(overlay + 8, overlay_callback | 1);
            machine.pending_screen = overlay;
            machine.screen_stack = vec![screen, overlay];
            machine.run_frame(100).unwrap();
            assert_eq!(
                machine.memory.r32(object + 16),
                if consumed == 0 { 42 } else { 0 }
            );
        }
    }

    #[test]
    fn screen_initialization_loads_resources_without_an_explicit_request() {
        let mut machine = CoolbarMachine::new_blank_for_tests();
        machine.initialize_screen();
        machine.state = super::super::MachineState::Ready;
        machine.cpu.reg_set(Mode::User, reg::CPSR, 0x10);
        let object = machine.allocate(64);
        let screen = object + 24;
        let callback = machine.allocate(6);
        for (i, word) in [0x212a, 0x6101, 0x4770].into_iter().enumerate() {
            machine.memory.w16(callback + i as u32 * 2, word);
        }
        machine.memory.w32(screen + 24, callback | 1);
        machine.pending_screen = screen;
        machine.screen_stack.push(screen);
        machine.run_frame(100).unwrap();
        assert_eq!(machine.memory.r32(object + 16), 42);
        machine.memory.w32(object + 16, 7);
        machine.run_frame(100).unwrap();
        assert_eq!(machine.memory.r32(object + 16), 7);
    }

    #[test]
    fn modal_screen_renders_above_the_underlying_screen() {
        let mut machine = CoolbarMachine::new_blank_for_tests();
        machine.initialize_screen();
        machine.state = super::super::MachineState::Ready;
        machine.cpu.reg_set(Mode::User, reg::CPSR, 0x10);
        let mut screens = Vec::new();
        for (pixel, color) in [(0, 0xf800), (1, 0x07e0)] {
            let object = machine.allocate(64);
            let screen = object + 24;
            machine.memory.w32(object, SCREEN_IMAGE + pixel * 2);
            machine.memory.w32(object + 4, color);
            let callback = machine.allocate(8);
            for (i, word) in [0x6801, 0x6842, 0x800a, 0x4770].into_iter().enumerate() {
                machine.memory.w16(callback + i as u32 * 2, word);
            }
            machine.memory.w32(screen + 12, callback | 1);
            screens.push(screen);
        }
        machine.pending_screen = screens[1];
        machine.screen_stack = screens;
        machine.run_frame(100).unwrap();
        assert_eq!(machine.memory.r16(SCREEN_IMAGE), 0xf800);
        assert_eq!(machine.memory.r16(SCREEN_IMAGE + 2), 0x07e0);
    }

    #[test]
    fn lcd_ucs2_measurement_and_drawing_use_guest_units() {
        for big_endian in [false, true] {
            let mut machine = CoolbarMachine::new_blank_for_tests();
            let mut memory = super::super::memory::MachineMemory::new(big_endian);
            memory.regions = std::mem::take(&mut machine.memory.regions);
            machine.memory = memory;
            machine.initialize_screen();
            let text = machine.allocate(8);
            for (i, unit) in [0x41, 0x4e2d, 0x42, 0].into_iter().enumerate() {
                machine.memory.w16(text + i as u32 * 2, unit);
            }
            machine.cpu.reg_set(Mode::User, 0, text);
            machine.handle_lcd_service(71);
            assert_eq!(machine.register(0), 32);
            for (i, value) in [text, 10, 20, 0xf800].into_iter().enumerate() {
                machine.cpu.reg_set(Mode::User, i as u8, value);
            }
            machine.handle_lcd_service(63);
            let pixels = machine.frame_pixels();
            assert!(pixels.contains(&0xff0000));
        }
    }

    #[test]
    fn lcd_text_rectangle_wraps_and_returns_occupied_size() {
        let mut machine = CoolbarMachine::new_blank_for_tests();
        machine.initialize_screen();
        let text = machine.allocate(8);
        machine.memory.write_bytes(text, b"ABCD\0");
        let stack = super::super::STACK_BASE + 0x100;
        machine.cpu.reg_set(Mode::User, reg::SP, stack);
        machine.memory.w32(stack, 36);
        machine.memory.w32(stack + 4, 0xffff);
        for (i, value) in [text, 10, 20, 16].into_iter().enumerate() {
            machine.cpu.reg_set(Mode::User, i as u8, value);
        }
        machine.handle_lcd_service(13);
        assert_eq!(machine.register(0), (2 << 16) | 16);
        let pixels = machine.frame_pixels();
        assert!(pixels[38 * 240..54 * 240].iter().any(|p| *p != 0));
        assert!(pixels[..20 * 240].iter().all(|p| *p == 0));
    }

    #[test]
    fn img_destroy_only_releases_heap_owned_image_kinds() {
        // The reference `vm_IMG_Destory` frees the pixel block and clears the
        // 12-byte header only when the kind byte at +8 is one of the
        // heap-owned kinds {1, 3, 4}; anything else is left untouched and the
        // kind byte comes back as the result. Guest screen-destroy callbacks
        // run this on images that outlive their screen, so an unconditional
        // release wipes data the next screen still draws.
        for kind in [0u8, 1, 2, 3, 4, 7] {
            let mut machine = CoolbarMachine::new_blank_for_tests();
            machine.initialize_screen();
            let image = machine.allocate(16);
            let pixels = machine.allocate(8);
            machine.memory.w32(image, pixels);
            machine.write_image_dims(image, 3, 1);
            machine.memory.w8(image + 8, kind);
            machine.memory.w32(pixels, 0x1234);
            machine.cpu.reg_set(Mode::User, 0, image);
            machine.release_oldlib_image();
            if matches!(kind, 1 | 3 | 4) {
                assert_eq!(machine.register(0), 0, "kind {kind} must free");
                assert_eq!(machine.memory.r32(image), 0);
                assert_eq!(machine.memory.r32(image + 4), 0);
                assert_eq!(machine.memory.r32(image + 8) & 0xff, 0);
            } else {
                assert_eq!(
                    machine.register(0),
                    u32::from(kind),
                    "kind {kind} must stay untouched"
                );
                assert_eq!(machine.memory.r32(image), pixels);
                assert_eq!(machine.memory.r8(image + 8), kind);
                assert_eq!(machine.memory.r32(pixels), 0x1234);
            }
        }
    }
}

#[cfg(test)]
mod alpha_storage_tests {
    use super::*;
    use image::ImageEncoder;

    fn image_machine(wide: bool, big_endian: bool) -> CoolbarMachine {
        let mut machine = CoolbarMachine::new_blank_for_tests();
        machine.wide_images = wide;
        let mut memory = super::super::memory::MachineMemory::new(big_endian);
        memory.regions = std::mem::take(&mut machine.memory.regions);
        machine.memory = memory;
        machine.initialize_screen();
        machine
    }

    // 3×2 with red, transparent green, and opaque black in the first row.
    const KEYED_GIF: &[u8] = &[
        0x01, 0, 0, 0, 0x2d, 0x81, 0, 0, 0xf8, 0, 0x07, 0xe0, 0, 0, 0, 0, 0x21, 0xf9, 0x04, 1, 0,
        0, 1, 0, 0x2c, 0, 0, 0, 0, 3, 0, 2, 0, 0, 8, 8, 0, 1, 4, 0x10, 0x20, 0x40, 0x60, 0x40, 0,
        0x3b,
    ];

    #[test]
    fn lcd_mapped_gif_exposes_raw_pixels_by_pointer_and_alpha_by_id() {
        let mut machine = image_machine(false, false);
        machine.resources.push(crate::machine::HostResource {
            name: "sprite.gif".into(),
            data: KEYED_GIF.to_vec(),
        });
        let package = machine.allocate(96);
        machine.load_main_resource_package(package);
        let source = machine.resource_data[0];
        let output = machine.allocate(12);
        machine.set_user_register(0, source);
        machine.set_user_register(1, output);
        machine.handle_lcd_service(49);
        let pixels = machine.memory.r32(output);
        assert_eq!(machine.memory.r16(pixels), 0xf800);
        assert_eq!(machine.memory.r16(pixels + 2), 0);
        assert_eq!(machine.memory.r16(pixels + 10), 0xf800);
        assert_eq!(machine.memory.r8(output + 8), 1);

        machine.set_user_register(0, 0);
        machine.set_user_register(1, package);
        machine.set_user_register(2, output);
        machine.handle_lcd_service(49);
        let pixels = machine.memory.r32(output);
        assert_eq!(machine.memory.r8(output + 8), IMAGE_ALPHA_BYTE_KIND);
        assert_eq!(
            machine.memory.r16(pixels + image_codec_name_bytes()),
            0xf800
        );
    }

    #[test]
    fn gif_stream_exposes_rgb565_rows_and_preserves_the_transparency_mask() {
        for big_endian in [false, true] {
            let mut machine = image_machine(false, big_endian);
            let source = machine.allocate(KEYED_GIF.len() as u32);
            machine.memory.write_bytes(source, KEYED_GIF);
            let output = machine.allocate(12);
            let image = machine.create_image_from_stream(source, output);
            assert_eq!(image, output);
            assert_eq!(machine.memory.r8(image + 8), 1);
            let pixels = machine.memory.r32(image);
            assert_eq!(machine.memory.r16(pixels), 0xf800);
            assert_eq!(machine.memory.r16(pixels + 2), 0);
            assert_eq!(machine.memory.r16(pixels + 10), 0xf800);

            for x in 0..3 {
                machine.memory.w16(SCREEN_IMAGE + 2 * x, 0xffff);
            }
            machine.blit_image(SCREEN_IMAGE_STRUCT, image, 0, 0, 3, 1, 0, 0, true);
            assert_eq!(machine.memory.r16(SCREEN_IMAGE), 0xf800);
            assert_eq!(machine.memory.r16(SCREEN_IMAGE + 2), 0xffff);
            assert_eq!(machine.memory.r16(SCREEN_IMAGE + 4), 0);
        }
    }

    #[test]
    fn scalar_lcd_rectangles_preserve_outline_bounds_and_image_destination() {
        for wide in [false, true] {
            for big_endian in [false, true] {
                for index in [17, 19] {
                    let mut machine = image_machine(wide, big_endian);
                    let stack = super::super::STACK_BASE + 0x100;
                    machine.set_user_register(reg::SP, stack);
                    machine.memory.w32(stack, 0xf800);
                    machine.memory.w32(stack + 4, 0x07e0);
                    for (i, value) in [5, 60, 10, 10].into_iter().enumerate() {
                        machine.set_user_register(i as u8, value);
                    }
                    machine.handle_lcd_service(index);
                    for y in 0..320 {
                        for x in 0..240 {
                            let inside = (5..15).contains(&x) && (60..70).contains(&y);
                            let edge = x == 5 || x == 14 || y == 60 || y == 69;
                            let expected = if inside && (index == 19 || edge) {
                                0xf800
                            } else {
                                0
                            };
                            assert_eq!(
                                machine.memory.r16(SCREEN_IMAGE + (y * 240 + x) * 2),
                                expected,
                                "scalar rectangle must stay within its screen bounds"
                            );
                        }
                    }
                    let image = machine.allocate(machine.image_header_len());
                    let pixels = machine.allocate(8 * 8 * 2);
                    machine.memory.w32(image, pixels);
                    machine.write_image_dims(image, 8, 8);
                    machine.memory.w32(stack, 4);
                    machine.memory.w32(stack + 4, 0x001f);
                    for (i, value) in [image, 1, 2, 4].into_iter().enumerate() {
                        machine.set_user_register(i as u8, value);
                    }
                    machine.handle_lcd_service(index);
                    for y in 0..8 {
                        for x in 0..8 {
                            let inside = (1..5).contains(&x) && (2..6).contains(&y);
                            let edge = x == 1 || x == 4 || y == 2 || y == 5;
                            let expected = if inside && (index == 19 || edge) {
                                0x001f
                            } else {
                                0
                            };
                            assert_eq!(machine.memory.r16(pixels + (y * 8 + x) * 2), expected);
                        }
                    }
                    assert_eq!(
                        machine.memory.r16(SCREEN_IMAGE + (60 * 240 + 5) * 2),
                        0xf800
                    );
                }
            }
        }
    }

    #[test]
    fn opaque_alpha_fits_guest_heap_and_preserves_clipped_pixels_after_save() {
        let mut rgba = Vec::new();
        let mut expected = Vec::new();
        for y in 0..2 {
            for x in 0..9 {
                let (pixel, color) = if [(0, 0), (8, 0), (1, 1)].contains(&(x, y)) {
                    ([255, 255, 255, 255], 0xffffff)
                } else if [(7, 0), (0, 1)].contains(&(x, y)) {
                    ([0, 0, 0, 255], 0)
                } else {
                    ([0, 255, 0, 255], 0x00ff00)
                };
                rgba.extend_from_slice(&pixel);
                expected.push(color);
            }
        }
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&rgba, 9, 2, image::ExtendedColorType::Rgba8)
            .unwrap();
        for wide in [false, true] {
            for big_endian in [false, true] {
                let mut machine = image_machine(wide, big_endian);
                let limit = super::super::MEMORY_BLOCK_POOL;
                machine.heap_cursor = limit - 64 - machine.image_header_len().next_multiple_of(8);
                machine.free_heap_blocks.clear();
                machine.memory.w32(limit, 0xa5a5_beef);
                let image = machine.create_image_from_bytes(&png, "compact alpha", 0, false);
                assert_ne!(
                    image, 0,
                    "valid image must fit without growing the guest heap"
                );
                let pixels = machine.memory.r32(image);
                assert_eq!(machine.allocation_size(pixels), Some(64));
                assert_eq!(machine.memory.r32(limit), 0xa5a5_beef);
                let mut state = vec![0; crate::save_state::SERIALIZED_SIZE];
                crate::save_state::encode_machine(&machine, 123, &mut state).unwrap();
                let mut restored = crate::save_state::decode_machine(&state, 123).unwrap();
                restored.fill_screen_rect(0, 0, 240, 20, 0x001f);
                restored.blit_image(SCREEN_IMAGE_STRUCT, image, 0, 0, 9, 2, 0, 0, true);
                restored.blit_image(SCREEN_IMAGE_STRUCT, image, 7, 0, 2, 2, 20, 10, true);
                let frame = restored.frame_pixels();
                assert_eq!(&frame[..9], &expected[..9]);
                assert_eq!(&frame[240..249], &expected[9..]);
                assert_eq!(&frame[2420..2422], &expected[7..9]);
                assert_eq!(&frame[2660..2662], &expected[16..18]);
            }
        }
    }

    #[test]
    fn transparent_sprites_expose_the_firmware_blitter_layout() {
        // Row 0: transparent red, opaque red, half-alpha red. Row 1: opaque.
        // Width 3 keeps pitch at 4, which exercises the pitch-strided rows
        // the guest sprite blitter reads (it advances by pitch-width per row).
        let mut rgba = Vec::new();
        for y in 0..2 {
            for x in 0..3 {
                let alpha = match (x, y) {
                    (0, _) => 0,
                    (2, 0) => 128,
                    _ => 255,
                };
                rgba.extend_from_slice(&[255, 0, 0, alpha]);
            }
        }
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&rgba, 3, 2, image::ExtendedColorType::Rgba8)
            .unwrap();
        for wide in [false, true] {
            for big_endian in [false, true] {
                let mut machine = image_machine(wide, big_endian);
                let image = machine.create_image_from_bytes(&png, "firmware sprite", 0, false);
                assert_ne!(image, 0);
                assert_eq!(
                    machine.memory.r8(image + machine.image_kind_offset()),
                    IMAGE_ALPHA_BYTE_KIND,
                    "the guest sprite blitter only blends images with this kind"
                );
                let pixels = machine.memory.r32(image);
                let name: String = (0..IMAGE_CODEC_NAME.encode_utf16().count())
                    .map(|index| machine.memory.r16(pixels + index as u32 * 2))
                    .map(|unit| char::from_u32(unit as u32).unwrap())
                    .collect();
                assert_eq!(name, IMAGE_CODEC_NAME);
                let pitch = 4;
                let plane = pixels + image_codec_name_bytes();
                for y in 0..2 {
                    for x in 0..3 {
                        assert_eq!(
                            machine.memory.r16(plane + (y * pitch + x) * 2),
                            0xf800,
                            "color plane rows must follow the rounded-up pitch"
                        );
                    }
                }
                let alpha_plane = plane + 2 * pitch * 2;
                assert_eq!(machine.memory.r8(alpha_plane), 0);
                assert_eq!(machine.memory.r8(alpha_plane + 1), u8::MAX);
                assert_eq!(machine.memory.r8(alpha_plane + 2), 128);
                assert_eq!(machine.memory.r8(alpha_plane + pitch), 0);
                for offset in 1..3 {
                    assert_eq!(machine.memory.r8(alpha_plane + pitch + offset), u8::MAX);
                }
                machine.fill_screen_rect(0, 0, 3, 2, 0x001f);
                machine.blit_image(SCREEN_IMAGE_STRUCT, image, 0, 0, 3, 2, 0, 0, true);
                let frame = machine.frame_pixels();
                assert_eq!(
                    &frame[..3],
                    &[0x0000ff, 0xff0000, 0x7b007b],
                    "transparent pixels skip, opaque copy, half alpha blends"
                );
                assert_eq!(
                    &frame[240..243],
                    &[0x0000ff, 0xff0000, 0xff0000],
                    "row 1 keeps the same transparent/opaque pattern"
                );
            }
        }
    }

    #[test]
    fn large_transparent_images_keep_the_compact_mask() {
        let (width, height) = (200u32, 100u32);
        let mut rgba = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let alpha = if (x, y) == (0, 0) { 0 } else { 255 };
                rgba.extend_from_slice(&[0, 255, 0, alpha]);
            }
        }
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&rgba, width, height, image::ExtendedColorType::Rgba8)
            .unwrap();
        let mut machine = image_machine(false, false);
        let image = machine.create_image_from_bytes(&png, "large overlay", 0, false);
        assert_ne!(image, 0);
        assert_eq!(machine.memory.r8(image + machine.image_kind_offset()), 1);
        let pixels = machine.memory.r32(image);
        let pixel_count = width * height;
        assert_eq!(
            machine.memory.r32(pixels + pixel_count * 2),
            IMAGE_ALPHA_BITS_TAG,
            "large images keep the compact bit mask to spare the guest heap"
        );
        machine.fill_screen_rect(0, 0, width as i32, height as i32, 0x001f);
        machine.blit_image(
            SCREEN_IMAGE_STRUCT,
            image,
            0,
            0,
            width as i32,
            height as i32,
            0,
            0,
            true,
        );
        let frame = machine.frame_pixels();
        assert_eq!(&frame[..2], &[0x0000ff, 0x00ff00]);
        assert_eq!(&frame[240..242], &[0x00ff00, 0x00ff00]);
    }

    #[test]
    fn legacy_byte_alpha_remains_readable_after_save() {
        for wide in [false, true] {
            for big_endian in [false, true] {
                let mut machine = image_machine(wide, big_endian);
                let image = machine.allocate(machine.image_header_len());
                let pixels = machine.allocate(24);
                machine.memory.w32(image, pixels);
                machine.write_image_dims(image, 2, 1);
                machine.memory.w16(pixels, 0);
                machine.memory.w16(pixels + 2, 0xffff);
                machine.memory.w32(pixels + 8, IMAGE_ALPHA_TAG);
                machine.memory.w32(pixels + 12, !IMAGE_ALPHA_TAG);
                machine.memory.write_bytes(pixels + 16, &[0, 1, 0, 0]);
                let mut state = vec![0; crate::save_state::SERIALIZED_SIZE];
                crate::save_state::encode_machine(&machine, 123, &mut state).unwrap();
                let mut restored = crate::save_state::decode_machine(&state, 123).unwrap();
                restored.fill_screen_rect(0, 0, 2, 1, 0x001f);
                restored.blit_image(SCREEN_IMAGE_STRUCT, image, 0, 0, 2, 1, 0, 0, true);
                assert_eq!(&restored.frame_pixels()[..2], &[0, 0x0000ff]);
            }
        }
    }

    #[test]
    fn lcd_slot_49_creates_an_image_from_a_data_package_id() {
        // The v3 fixed-manager LCD table reaches IMG_CreateImageFormIdEx at
        // slot 49 as (resource id, DF_DataPackage *, output image). Treating
        // that call as a stream decode left every image header zeroed, so the
        // guest blitted NULL images and the reported title only ever showed
        // its loading overlay.
        let mut machine = image_machine(false, true);
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(
                &[255, 0, 0, 255, 0, 255, 0, 255],
                2,
                1,
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        let stream = machine.allocate(png.len() as u32);
        machine.memory.write_bytes(stream, &png);
        let package = machine.allocate(0x40);
        machine.memory.write_bytes(package, &[0; 0x40]);
        let ids = machine.allocate(2);
        let data = machine.allocate(4);
        machine.memory.w8(package, 1);
        machine.memory.w16(package + 8, 1);
        machine.memory.w32(package + 16, data);
        machine.memory.w32(package + 20, ids);
        machine.memory.w16(ids, 0);
        machine.memory.w32(data, stream);
        let output = machine.allocate(machine.image_header_len());
        machine.set_user_register(0, 0);
        machine.set_user_register(1, package);
        machine.set_user_register(2, output);
        machine.handle_lcd_service(49);
        assert_ne!(
            machine.memory.r32(output),
            0,
            "image-id calls must decode the packaged resource into the output header"
        );
        assert_eq!(machine.image_dims(output), (2, 1));
    }

    #[test]
    fn game_lcd_image_clear_reclaims_the_pixel_allocation() {
        // Guests release a picture library by clearing every image header
        // through game LCD slot 11 and only then freeing the header slots, so
        // the slot must reclaim the pixel buffer the image owns. Clearing the
        // header alone leaked every decoded picture until the heap pool ran
        // out and later decodes failed (钻石迷情3 re-entry rendered black).
        let mut machine = CoolbarMachine::new_blank_for_tests();
        machine.initialize_screen();
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(
                &[255, 0, 0, 255, 0, 255, 0, 255],
                2,
                1,
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        let image = machine.create_image_from_bytes(&png, "clear test", 0, false);
        assert_ne!(image, 0);
        let pixels = machine.memory.r32(image);
        assert_ne!(pixels, 0);
        let header = machine.allocate(8);
        assert_ne!(header, 0);

        machine.cpu.reg_set(armv4t_emu::Mode::User, 0, image);
        machine.handle_game_lcd_service(11);

        // The header is zeroed and the pixel allocation is back on the heap.
        for offset in (0..12).step_by(4) {
            assert_eq!(machine.memory.r32(image + offset), 0);
        }
        assert!(!machine.heap_allocations.contains_key(&pixels));
        let reclaimed = machine.allocate(24);
        assert_ne!(reclaimed, 0);
        assert_eq!(reclaimed, pixels);

        // Repeated create/clear cycles keep reclaiming the same space instead
        // of walking the pool forward until allocations fail.
        let mut images = Vec::new();
        for _ in 0..64 {
            let image = machine.create_image_from_bytes(&png, "clear cycle", 0, false);
            assert_ne!(image, 0, "create/clear cycle must not exhaust the heap");
            machine.cpu.reg_set(armv4t_emu::Mode::User, 0, image);
            machine.handle_game_lcd_service(11);
            images.push(image);
        }
        let _ = images;
    }
}
