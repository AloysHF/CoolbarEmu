//! Interactive virtual phone keypad shared by the standalone frontend and the
//! libretro core.
//!
//! The keypad exposes exactly the eighteen guest keys the Coolbar ABI defines:
//! digits 0-9, left/right soft keys, OK, the four directions, and `*`/`#`. The
//! guest has no separate call or hang-up key codes, so those two cells of the
//! down-arrow row stay empty rather than holding invented buttons.
//!
//! # Orientation
//!
//! The layout adapts to the screen orientation. A portrait screen draws a
//! phone-shaped 3x7 grid in a dock below the game. A landscape screen splits
//! the keys into two side rails flanking the centred game view: directions,
//! soft keys and OK on the left, the T9 digit pad (and `*`/`#`) on the right.
//! By default the guest screen's own aspect ratio picks the orientation; a
//! frontend that knows the host display orientation (a phone held sideways
//! while a portrait game runs) can override it with [`KeypadOrientation`].
//! Rendering and hit testing use the same [`Layout`], which keeps the standalone
//! window and the libretro framebuffer geometry in lockstep.

/// Guest key code for the left soft key.
pub const KEY_LEFT_SOFT: u8 = 12;
/// Guest key code for the right soft key.
pub const KEY_RIGHT_SOFT: u8 = 13;
/// Guest key code for OK/confirm.
pub const KEY_OK: u8 = 14;
/// Guest key code for left.
pub const KEY_LEFT: u8 = 15;
/// Guest key code for right.
pub const KEY_RIGHT: u8 = 16;
/// Guest key code for up.
pub const KEY_UP: u8 = 17;
/// Guest key code for down.
pub const KEY_DOWN: u8 = 18;
/// Guest key code for `*`.
pub const KEY_STAR: u8 = 19;
/// Guest key code for `#`.
pub const KEY_HASH: u8 = 20;

/// Number of keypad columns in the portrait grid.
pub const COLUMNS: usize = 3;
/// Number of keypad rows in the portrait grid.
///
/// Seven rows keep the reference phone's shape: soft keys and up, left/OK/
/// right, down alone on its row, then the three T9 digit rows and `*`/0/`#`.
pub const ROWS: usize = 7;

/// One keypad button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeypadButton {
    /// Guest key code written when the button is pressed.
    pub key: u8,
    /// Short ASCII label drawn on the button.
    pub label: &'static str,
}

const fn button(key: u8, label: &'static str) -> Option<KeypadButton> {
    Some(KeypadButton { key, label })
}

/// Empty cell in the grid. The down row keeps its two call/hang-up cells
/// empty, so these placeholders keep the table rectangular.
const EMPTY: Option<KeypadButton> = None;

/// Phone-style grid: soft keys and directions on top, T9 digits below.
pub const BUTTONS: [[Option<KeypadButton>; COLUMNS]; ROWS] = [
    [
        button(KEY_LEFT_SOFT, "L"),
        button(KEY_UP, "^"),
        button(KEY_RIGHT_SOFT, "R"),
    ],
    [
        button(KEY_LEFT, "<"),
        button(KEY_OK, "OK"),
        button(KEY_RIGHT, ">"),
    ],
    [EMPTY, button(KEY_DOWN, "v"), EMPTY],
    [button(1, "1"), button(2, "2"), button(3, "3")],
    [button(4, "4"), button(5, "5"), button(6, "6")],
    [button(7, "7"), button(8, "8"), button(9, "9")],
    [button(KEY_STAR, "*"), button(0, "0"), button(KEY_HASH, "#")],
];

/// Columns in each landscape side rail.
const LANDSCAPE_COLUMNS: usize = 3;
/// Rows in each landscape side rail.
const LANDSCAPE_ROWS: usize = 4;

/// Left side rail of the landscape layout: the four directions, soft keys and
/// OK in a 3x4 grid. The call/hang-up slots stay empty because the guest has
/// no such key codes.
const LANDSCAPE_LEFT: [[Option<KeypadButton>; LANDSCAPE_COLUMNS]; LANDSCAPE_ROWS] = [
    [
        button(KEY_LEFT_SOFT, "L"),
        button(KEY_UP, "^"),
        button(KEY_RIGHT_SOFT, "R"),
    ],
    [
        button(KEY_LEFT, "<"),
        button(KEY_OK, "OK"),
        button(KEY_RIGHT, ">"),
    ],
    [EMPTY, button(KEY_DOWN, "v"), EMPTY],
    [EMPTY, EMPTY, EMPTY],
];

/// Right side rail of the landscape layout: the T9 digit pad plus `*`/`#` in
/// a 3x4 grid.
const LANDSCAPE_RIGHT: [[Option<KeypadButton>; LANDSCAPE_COLUMNS]; LANDSCAPE_ROWS] = [
    [button(1, "1"), button(2, "2"), button(3, "3")],
    [button(4, "4"), button(5, "5"), button(6, "6")],
    [button(7, "7"), button(8, "8"), button(9, "9")],
    [button(KEY_STAR, "*"), button(0, "0"), button(KEY_HASH, "#")],
];

/// Tracks which keypad button the pointer is currently holding.
///
/// This only records the key. Front ends OR [`KeypadHold::held`] into the
/// single per-frame key mask they write with
/// [`CoolbarMachine::set_key_bits`](crate::CoolbarMachine::set_key_bits), so a
/// held button stays a plain held bit for the whole press. Writing it as its
/// own pass after the keyboard would flip the guest bit twice per frame
/// (released, then pressed again), and the guest would see a fresh press on
/// every frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeypadHold {
    held: Option<u8>,
}

impl KeypadHold {
    /// Key currently held by the keypad.
    pub fn held(&self) -> Option<u8> {
        self.held
    }

    /// Replace the tracked key. Dragging to another button changes it, and
    /// leaving the dock clears it.
    pub fn set(&mut self, target: Option<u8>) {
        self.held = target;
    }

    /// Drop the tracked key, for example when the pointer leaves the window.
    pub fn clear(&mut self) {
        self.held = None;
    }
}

/// Dock background: near-black so the guest screen keeps the eye.
const COLOR_PANEL: u32 = 0x000C_1117;
/// Light rule marking the top edge of the dock.
const COLOR_PANEL_RULE: u32 = 0x0026_3345;
/// Dark line under the rule, so the dock edge reads as inset.
const COLOR_PANEL_INNER_SHADOW: u32 = 0x0004_0609;
/// Idle chip face.
const COLOR_CHIP: u32 = 0x001B_2431;
/// One-pixel light along the top of an idle chip.
const COLOR_CHIP_HIGHLIGHT: u32 = 0x002C_3B4F;
/// One-pixel shade along the bottom of an idle chip.
const COLOR_CHIP_SHADOW: u32 = 0x0008_0B10;
/// Idle label on a digit key.
const COLOR_LABEL_DIGIT: u32 = 0x00E9_EFF8;
/// Idle label on a soft key.
const COLOR_LABEL_SOFT: u32 = 0x00FF_B168;
/// Idle label on a direction key.
const COLOR_LABEL_DPAD: u32 = 0x0062_CBF7;
/// Idle label on OK.
const COLOR_LABEL_OK: u32 = 0x004A_DE80;
/// Idle label on `*` and `#`.
const COLOR_LABEL_SYMBOL: u32 = 0x00C6_A8FF;
/// Text drawn on a lit chip.
const COLOR_LABEL_INK: u32 = 0x0009_0D13;
/// Lit face for a soft key.
const COLOR_SOFT_PRESSED: u32 = 0x00E8_833C;
/// Lit face for OK.
const COLOR_OK_PRESSED: u32 = 0x002F_C46E;
/// Lit face for a direction key.
const COLOR_DPAD_PRESSED: u32 = 0x002A_9FD0;
/// Lit face for a digit key; digits stay neutral instead of tinted.
const COLOR_DIGIT_PRESSED: u32 = 0x0059_6A81;
/// Lit face for `*` and `#`.
const COLOR_SYMBOL_PRESSED: u32 = 0x00A4_7BE8;

/// How one button is painted when idle and while held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ChipStyle {
    /// Label color while the chip is idle.
    label: u32,
    /// Face color while the chip is held.
    pressed: u32,
    /// Label color while the chip is held.
    ink: u32,
}

/// Resolve the accent group for a guest key.
fn style(key: u8) -> ChipStyle {
    let (label, pressed) = match key {
        KEY_LEFT_SOFT | KEY_RIGHT_SOFT => (COLOR_LABEL_SOFT, COLOR_SOFT_PRESSED),
        KEY_OK => (COLOR_LABEL_OK, COLOR_OK_PRESSED),
        KEY_LEFT | KEY_RIGHT | KEY_UP | KEY_DOWN => (COLOR_LABEL_DPAD, COLOR_DPAD_PRESSED),
        KEY_STAR | KEY_HASH => (COLOR_LABEL_SYMBOL, COLOR_SYMBOL_PRESSED),
        _ => (COLOR_LABEL_DIGIT, COLOR_DIGIT_PRESSED),
    };
    // Digits keep a light label on their lit face; the tinted function keys
    // need dark ink to stay legible.
    let ink = if pressed == COLOR_DIGIT_PRESSED {
        COLOR_LABEL_DIGIT
    } else {
        COLOR_LABEL_INK
    };
    ChipStyle {
        label,
        pressed,
        ink,
    }
}

/// Integer rectangle in canvas coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width in pixels.
    pub width: i32,
    /// Height in pixels.
    pub height: i32,
}

impl Rect {
    /// Whether `(x, y)` lies inside the rectangle.
    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }
}

/// Largest chip width-to-height ratio. Without this cap a wide landscape
/// canvas turns the chips into flat bars; capping them centres the grid and
/// keeps the keys close to phone proportions.
const MAX_CHIP_ASPECT: i32 = 7; // 7/2 = 3.5
/// Divisor paired with [`MAX_CHIP_ASPECT`].
const MAX_CHIP_ASPECT_DIVISOR: i32 = 2;

/// Which way the keypad layout faces.
///
/// [`Auto`](Self::Auto) follows the guest screen aspect ratio. Frontends that
/// know the host display orientation (for example a phone held sideways while
/// a portrait game runs) override it so the keypad follows the phone instead.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeypadOrientation {
    /// Pick from the guest screen aspect ratio.
    #[default]
    Auto,
    /// Bottom dock, as on a portrait phone.
    Portrait,
    /// Side rails, as on a landscape phone.
    Landscape,
}

/// Resolved keypad geometry for one guest screen size, in canvas coordinates.
///
/// Portrait layouts place a 3x7 dock below the guest screen; landscape layouts
/// place two side rails flanking a centred guest screen. The orientation comes
/// from [`KeypadOrientation`] (guest aspect ratio by default).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Guest screen width, in pixels.
    guest_width: i32,
    /// Guest screen height, in pixels.
    guest_height: i32,
    /// Whether this is a landscape (side-rail) layout.
    landscape: bool,
    /// Canvas width: guest width (portrait) or guest width plus both rails.
    canvas_width: i32,
    /// Canvas height: guest height plus dock (portrait) or guest height.
    canvas_height: i32,
    /// Left offset of the guest screen inside the canvas (rail width on the
    /// left when landscape, zero otherwise).
    guest_x: i32,
    /// Margin around the key area.
    margin: i32,
    /// Gap between adjacent keys.
    gap: i32,
    /// Chip width.
    key_width: i32,
    /// Chip height.
    key_height: i32,
    /// Left edge of the portrait grid, or zero in landscape.
    origin_x: i32,
    /// Top edge of the portrait dock, or zero in landscape.
    dock_y: i32,
    /// Top edge of the left and right landscape rails. Each rail is vertically
    /// centred in the guest height, so a rail with fewer used rows (the left
    /// one) sits in the middle instead of hugging the top edge.
    rail_top: [i32; 2],
}

/// Number of leading rows a landscape rail actually uses.
fn rail_used_rows(rail: &[[Option<KeypadButton>; LANDSCAPE_COLUMNS]; LANDSCAPE_ROWS]) -> i32 {
    rail.iter()
        .rposition(|row| row.iter().any(Option::is_some))
        .map_or(0, |row| row as i32 + 1)
}

impl Layout {
    /// Build the layout for a guest screen of `width` x `height` pixels,
    /// choosing the orientation from the guest aspect ratio.
    ///
    /// A landscape screen (`width > height`) places keys in two side rails; a
    /// portrait screen keeps the classic dock below the game.
    pub fn new(width: u32, height: u32) -> Self {
        Self::with_orientation(width, height, KeypadOrientation::Auto)
    }

    /// Build the layout for a guest screen with an explicit orientation.
    ///
    /// `KeypadOrientation::Auto` keeps the guest-aspect choice of
    /// [`Layout::new`]; the other variants let the host display orientation
    /// decide how the keypad sits around the guest.
    pub fn with_orientation(width: u32, height: u32, orientation: KeypadOrientation) -> Self {
        let width = width.max(3) as i32;
        let height = height.max(3) as i32;
        let landscape = match orientation {
            KeypadOrientation::Auto => width > height,
            KeypadOrientation::Portrait => false,
            KeypadOrientation::Landscape => true,
        };
        if landscape {
            Self::landscape(width, height)
        } else {
            Self::portrait(width, height)
        }
    }

    /// Portrait geometry: a 3x7 grid in a dock below the guest screen.
    fn portrait(guest_width: i32, guest_height: i32) -> Self {
        let metrics = Metrics::for_width(guest_width as u32);
        // Never let the dock grow taller than the guest screen it sits under.
        // Landscape titles are wider, which would otherwise produce 40 px keys
        // and a dock taller than the game itself.
        let available = guest_height - 2 * metrics.margin - (ROWS as i32 - 1) * metrics.gap;
        let key_height = if available > 0 {
            metrics.key_height.min((available / ROWS as i32).max(20))
        } else {
            metrics.key_height
        };
        let key_width = metrics
            .key_width
            .min(key_height * MAX_CHIP_ASPECT / MAX_CHIP_ASPECT_DIVISOR)
            .max(1);
        let grid_width = COLUMNS as i32 * key_width + (COLUMNS as i32 - 1) * metrics.gap;
        let dock_height =
            2 * metrics.margin + ROWS as i32 * key_height + (ROWS as i32 - 1) * metrics.gap;
        Self {
            guest_width,
            guest_height,
            landscape: false,
            canvas_width: guest_width,
            canvas_height: guest_height + dock_height,
            guest_x: 0,
            margin: metrics.margin,
            gap: metrics.gap,
            key_width,
            key_height,
            origin_x: ((guest_width - grid_width) / 2).max(metrics.margin),
            dock_y: guest_height,
            rail_top: [0, 0],
        }
    }

    /// Landscape geometry: two 3x4 side rails flanking the centred guest
    /// screen.
    fn landscape(guest_width: i32, guest_height: i32) -> Self {
        // Each rail is a 3x4 grid. Size chips from the guest screen height so
        // the four rows fit without overflowing, then keep them near-square so
        // the rails stay compact and readable.
        let margin = (guest_height / 40).clamp(2, 8);
        let gap = (guest_height / 80).clamp(1, 4);
        let rows = LANDSCAPE_ROWS as i32;
        let available = guest_height - 2 * margin - (rows - 1) * gap;
        let key_height = if available > 0 {
            (available / rows).clamp(10, 44)
        } else {
            10
        };
        // Near-square chips; the three columns must fit inside a rail that
        // stays a small fraction of the guest screen width.
        let key_width = key_height.clamp(14, 48).min((guest_height / 2) - margin);

        let rail_grid_width =
            LANDSCAPE_COLUMNS as i32 * key_width + (LANDSCAPE_COLUMNS as i32 - 1) * gap;
        let rail_width = 2 * margin + rail_grid_width;
        let canvas_width = guest_width + 2 * rail_width;

        // Centre each rail's used rows vertically so a shorter rail (the left
        // one, which has no fourth row) floats in the middle instead of
        // bunching up at the top.
        let rail_top = |rows: i32| -> i32 {
            if rows <= 0 {
                0
            } else {
                let used = rows * key_height + (rows - 1) * gap;
                ((guest_height - used) / 2).max(margin)
            }
        };
        let left_top = rail_top(rail_used_rows(&LANDSCAPE_LEFT));
        let right_top = rail_top(rail_used_rows(&LANDSCAPE_RIGHT));

        Self {
            guest_width,
            guest_height,
            landscape: true,
            canvas_width,
            canvas_height: guest_height,
            guest_x: rail_width,
            margin,
            gap,
            key_width,
            key_height,
            origin_x: 0,
            dock_y: 0,
            rail_top: [left_top, right_top],
        }
    }

    /// Height of the keypad dock for a guest `width` x `height`.
    ///
    /// In landscape there is no dock; the returned value is zero and the
    /// canvas grows sideways instead.
    pub fn dock_height(width: u32, height: u32) -> u32 {
        let layout = Self::new(width, height);
        if layout.landscape {
            0
        } else {
            layout.canvas_height - layout.guest_height
        }
        .max(1) as u32
    }

    /// Canvas width that fits the guest screen plus the keypad area.
    pub fn canvas_width(width: u32, height: u32) -> u32 {
        Self::new(width, height).canvas_width as u32
    }

    /// Canvas height that fits the guest screen plus the keypad dock.
    pub fn canvas_height(width: u32, height: u32) -> u32 {
        Self::new(width, height).canvas_height as u32
    }

    /// Canvas size (width, height) that fits the guest screen plus the keypad
    /// area for this layout's orientation.
    pub fn canvas_size(&self) -> (u32, u32) {
        (self.canvas_width as u32, self.canvas_height as u32)
    }

    /// Left offset of the guest screen inside the canvas. Zero in portrait;
    /// the left rail width in landscape.
    pub fn guest_x(&self) -> i32 {
        self.guest_x
    }

    /// Top edge of the guest screen inside the canvas. Always zero.
    pub fn guest_y(&self) -> i32 {
        0
    }

    /// Whether this layout places keys in side rails (landscape).
    pub fn is_landscape(&self) -> bool {
        self.landscape
    }

    /// Top edge of the dock in canvas coordinates (portrait only).
    pub fn dock_y(&self) -> i32 {
        self.dock_y
    }

    /// Dock height in pixels (portrait only).
    pub fn height(&self) -> i32 {
        self.canvas_height - self.guest_height
    }

    /// Width of the canvas this layout was built for.
    pub fn width(&self) -> i32 {
        self.canvas_width
    }

    /// Rectangle occupied by the button at `row`/`column` in the portrait grid.
    /// Returns `None` in landscape layouts.
    pub fn button_rect(&self, row: usize, column: usize) -> Option<Rect> {
        if self.landscape {
            return None;
        }
        if row >= ROWS || column >= COLUMNS {
            return None;
        }
        Some(Rect {
            x: self.origin_x + column as i32 * (self.key_width + self.gap),
            y: self.dock_y + self.margin + row as i32 * (self.key_height + self.gap),
            width: self.key_width,
            height: self.key_height,
        })
    }

    /// Rectangle of the button at `row`/`column` in the left landscape rail.
    fn landscape_left_rect(&self, row: usize, column: usize) -> Option<Rect> {
        if row >= LANDSCAPE_ROWS || column >= LANDSCAPE_COLUMNS {
            return None;
        }
        Some(Rect {
            x: self.margin + column as i32 * (self.key_width + self.gap),
            y: self.rail_top[0] + row as i32 * (self.key_height + self.gap),
            width: self.key_width,
            height: self.key_height,
        })
    }

    /// Rectangle of the button at `row`/`column` in the right landscape rail.
    fn landscape_right_rect(&self, row: usize, column: usize) -> Option<Rect> {
        if row >= LANDSCAPE_ROWS || column >= LANDSCAPE_COLUMNS {
            return None;
        }
        let right_origin_x = self.guest_x + self.guest_width + self.margin;
        Some(Rect {
            x: right_origin_x + column as i32 * (self.key_width + self.gap),
            y: self.rail_top[1] + row as i32 * (self.key_height + self.gap),
            width: self.key_width,
            height: self.key_height,
        })
    }

    /// Resolve a canvas point to the button under it, if any.
    pub fn button_at(&self, x: i32, y: i32) -> Option<KeypadButton> {
        if self.landscape {
            return self.landscape_button_at(x, y);
        }
        if y < self.dock_y || y >= self.dock_y + self.height() {
            return None;
        }
        for (row, row_buttons) in BUTTONS.iter().enumerate() {
            for (column, button) in row_buttons.iter().enumerate() {
                let Some(button) = button else {
                    continue;
                };
                if self
                    .button_rect(row, column)
                    .is_some_and(|rect| rect.contains(x, y))
                {
                    return Some(*button);
                }
            }
        }
        None
    }

    /// Hit-test the two landscape rails.
    fn landscape_button_at(&self, x: i32, y: i32) -> Option<KeypadButton> {
        for (row, row_buttons) in LANDSCAPE_LEFT.iter().enumerate() {
            for (column, button) in row_buttons.iter().enumerate() {
                let Some(button) = button else {
                    continue;
                };
                if self
                    .landscape_left_rect(row, column)
                    .is_some_and(|rect| rect.contains(x, y))
                {
                    return Some(*button);
                }
            }
        }
        for (row, row_buttons) in LANDSCAPE_RIGHT.iter().enumerate() {
            for (column, button) in row_buttons.iter().enumerate() {
                let Some(button) = button else {
                    continue;
                };
                if self
                    .landscape_right_rect(row, column)
                    .is_some_and(|rect| rect.contains(x, y))
                {
                    return Some(*button);
                }
            }
        }
        None
    }

    /// Whether `(x, y)` lies inside the keypad area (rail or dock), including
    /// gaps. Front ends use this to decide whether a tap belongs to the keypad
    /// or should fall through to the guest screen.
    pub fn in_keypad_area(&self, x: i32, y: i32) -> bool {
        if self.landscape {
            x < self.guest_x || x >= self.guest_x + self.guest_width
        } else {
            y >= self.dock_y
        }
    }
}

/// Raw metrics derived from the canvas width.
struct Metrics {
    margin: i32,
    gap: i32,
    key_width: i32,
    key_height: i32,
}

impl Metrics {
    fn for_width(width: u32) -> Self {
        let width = width.max(3) as i32;
        let margin = (width / 40).clamp(2, 8);
        let gap = (width / 60).clamp(2, 6);
        let key_width = ((width - 2 * margin - (COLUMNS as i32 - 1) * gap) / COLUMNS as i32).max(1);
        let key_height = ((key_width * 2 + 2) / 5).clamp(26, 40);
        Self {
            margin,
            gap,
            key_width,
            key_height,
        }
    }
}

/// Draw the keypad area into `buffer`, which must hold
/// `canvas_width * canvas_height` XRGB8888 pixels. `guest_width` x
/// `guest_height` is the guest screen size; the guest frame must already be
/// copied into the canvas at [`Layout::guest_x`]/[`Layout::guest_y`]. The
/// keypad area is painted around it, leaving the guest pixels untouched.
pub fn draw(
    buffer: &mut [u32],
    canvas_width: u32,
    canvas_height: u32,
    guest_width: u32,
    guest_height: u32,
    held: u32,
) {
    draw_with_orientation(
        buffer,
        canvas_width,
        canvas_height,
        guest_width,
        guest_height,
        KeypadOrientation::Auto,
        held,
    );
}

/// Draw the keypad for an explicit orientation.
///
/// [`draw`] picks the orientation from the guest aspect ratio; frontends that
/// know the host display orientation pass it here so the drawn layout matches
/// the canvas and hit-testing layout.
pub fn draw_with_orientation(
    buffer: &mut [u32],
    canvas_width: u32,
    canvas_height: u32,
    guest_width: u32,
    guest_height: u32,
    orientation: KeypadOrientation,
    held: u32,
) {
    let Some(expected) = (canvas_width as usize).checked_mul(canvas_height as usize) else {
        return;
    };
    if canvas_width == 0 || canvas_height == 0 || buffer.len() < expected {
        return;
    }

    let layout = Layout::with_orientation(guest_width, guest_height, orientation);
    let width_i32 = canvas_width as i32;
    let canvas_height_i32 = canvas_height as i32;

    if layout.landscape {
        draw_landscape(buffer, width_i32, canvas_height_i32, &layout, held);
    } else {
        draw_portrait(buffer, width_i32, canvas_height_i32, &layout, held);
    }
}

fn draw_portrait(buffer: &mut [u32], width: i32, height: i32, layout: &Layout, held: u32) {
    fill_rect(
        buffer,
        width,
        height,
        0,
        layout.dock_y,
        width,
        layout.height(),
        COLOR_PANEL,
    );
    // A light rule plus a dark line under it makes the dock read as a recess
    // cut below the screen instead of a flat band.
    fill_rect(
        buffer,
        width,
        height,
        0,
        layout.dock_y,
        width,
        1,
        COLOR_PANEL_RULE,
    );
    fill_rect(
        buffer,
        width,
        height,
        0,
        layout.dock_y + 1,
        width,
        1,
        COLOR_PANEL_INNER_SHADOW,
    );

    for (row, row_buttons) in BUTTONS.iter().enumerate() {
        for (column, button) in row_buttons.iter().enumerate() {
            let Some(button) = button else {
                continue;
            };
            let Some(rect) = layout.button_rect(row, column) else {
                continue;
            };
            draw_chip(
                buffer,
                width,
                height,
                rect,
                button.label,
                held & (1 << button.key) != 0,
                style(button.key),
            );
        }
    }
}

fn draw_landscape(buffer: &mut [u32], width: i32, height: i32, layout: &Layout, held: u32) {
    // Paint both rails' background, leaving the centred guest area untouched.
    fill_rect(
        buffer,
        width,
        height,
        0,
        0,
        layout.guest_x,
        height,
        COLOR_PANEL,
    );
    let right_x = layout.guest_x + layout.guest_width;
    fill_rect(
        buffer,
        width,
        height,
        right_x,
        0,
        width - right_x,
        height,
        COLOR_PANEL,
    );
    // A light rule on the inner edge of each rail marks the boundary with the
    // game view.
    fill_rect(
        buffer,
        width,
        height,
        layout.guest_x - 1,
        0,
        1,
        height,
        COLOR_PANEL_RULE,
    );
    fill_rect(
        buffer,
        width,
        height,
        right_x,
        0,
        1,
        height,
        COLOR_PANEL_RULE,
    );

    for (row, row_buttons) in LANDSCAPE_LEFT.iter().enumerate() {
        for (column, button) in row_buttons.iter().enumerate() {
            let Some(button) = button else {
                continue;
            };
            let Some(rect) = layout.landscape_left_rect(row, column) else {
                continue;
            };
            draw_chip(
                buffer,
                width,
                height,
                rect,
                button.label,
                held & (1 << button.key) != 0,
                style(button.key),
            );
        }
    }
    for (row, row_buttons) in LANDSCAPE_RIGHT.iter().enumerate() {
        for (column, button) in row_buttons.iter().enumerate() {
            let Some(button) = button else {
                continue;
            };
            let Some(rect) = layout.landscape_right_rect(row, column) else {
                continue;
            };
            draw_chip(
                buffer,
                width,
                height,
                rect,
                button.label,
                held & (1 << button.key) != 0,
                style(button.key),
            );
        }
    }
}

fn draw_chip(
    buffer: &mut [u32],
    width: i32,
    height: i32,
    rect: Rect,
    label: &str,
    pressed: bool,
    style: ChipStyle,
) {
    if rect.width <= 0 || rect.height <= 0 {
        return;
    }
    let radius = chip_radius(rect);
    fill_rounded_rect(
        buffer,
        width,
        height,
        rect,
        radius,
        if pressed { style.pressed } else { COLOR_CHIP },
    );
    if !pressed {
        // A lit top edge and a shaded bottom edge give the key thickness
        // without an outline, which reads cheap at this size.
        draw_rounded_row(buffer, width, height, rect, radius, 0, COLOR_CHIP_HIGHLIGHT);
        draw_rounded_row(
            buffer,
            width,
            height,
            rect,
            radius,
            rect.height - 1,
            COLOR_CHIP_SHADOW,
        );
    }
    draw_text_centered(
        buffer,
        width,
        height,
        rect,
        label,
        if pressed { style.ink } else { style.label },
    );
}

/// Corner radius for a chip, capped so wide keys never become pills.
fn chip_radius(rect: Rect) -> i32 {
    (rect.height / 5)
        .clamp(2, 6)
        .min(rect.width / 2)
        .min(rect.height / 2)
}

/// Horizontal inset of each row of a quarter-circle corner, outermost row
/// first.
fn corner_insets(radius: i32) -> &'static [i32] {
    match radius {
        0 | 1 => &[0],
        2 => &[1],
        3 => &[2, 1],
        4 => &[3, 1, 1],
        5 => &[3, 2, 1, 1],
        _ => &[4, 3, 2, 1, 1],
    }
}

/// Horizontal inset of `row` inside a rounded rectangle.
fn rounded_row_inset(row: i32, height: i32, radius: i32) -> i32 {
    if height <= 0 {
        return 0;
    }
    let insets = corner_insets(radius);
    let depth = if row < insets.len() as i32 {
        row
    } else if row >= height - insets.len() as i32 {
        height - 1 - row
    } else {
        return 0;
    };
    insets.get(depth.max(0) as usize).copied().unwrap_or(0)
}

fn fill_rounded_rect(
    buffer: &mut [u32],
    width: i32,
    height: i32,
    rect: Rect,
    radius: i32,
    color: u32,
) {
    if rect.width <= 0 || rect.height <= 0 {
        return;
    }
    for row in 0..rect.height {
        let inset = rounded_row_inset(row, rect.height, radius);
        fill_rect(
            buffer,
            width,
            height,
            rect.x + inset,
            rect.y + row,
            rect.width - 2 * inset,
            1,
            color,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_rounded_row(
    buffer: &mut [u32],
    width: i32,
    height: i32,
    rect: Rect,
    radius: i32,
    row: i32,
    color: u32,
) {
    if row < 0 || row >= rect.height {
        return;
    }
    let inset = rounded_row_inset(row, rect.height, radius);
    fill_rect(
        buffer,
        width,
        height,
        rect.x + inset,
        rect.y + row,
        rect.width - 2 * inset,
        1,
        color,
    );
}

#[allow(clippy::too_many_arguments)]
fn fill_rect(
    buffer: &mut [u32],
    width: i32,
    height: i32,
    x: i32,
    y: i32,
    rect_width: i32,
    rect_height: i32,
    color: u32,
) {
    if rect_width <= 0 || rect_height <= 0 || width <= 0 || height <= 0 {
        return;
    }
    for pixel_y in y.max(0)..(y + rect_height).min(height) {
        for pixel_x in x.max(0)..(x + rect_width).min(width) {
            buffer[pixel_y as usize * width as usize + pixel_x as usize] = color;
        }
    }
}

/// Glyph cell width in pixels before scaling.
const GLYPH_WIDTH: i32 = 5;
/// Glyph cell height in pixels before scaling.
const GLYPH_HEIGHT: i32 = 7;
/// Space between two glyph cells, in unscaled pixels.
const GLYPH_GAP: i32 = 1;

fn draw_text_centered(
    buffer: &mut [u32],
    width: i32,
    height: i32,
    rect: Rect,
    text: &str,
    color: u32,
) {
    let count = text.chars().count() as i32;
    if count <= 0 || rect.width <= 0 || rect.height <= 0 {
        return;
    }
    let columns = count * GLYPH_WIDTH + (count - 1) * GLYPH_GAP;
    // Largest integer scale that keeps the label inside the chip; the 4/8 px
    // margins stop a two-letter label from touching the rounded corners.
    let scale = ((rect.height - 4) / GLYPH_HEIGHT)
        .min((rect.width - 8) / columns)
        .max(1);
    let text_width = columns * scale;
    let origin_x = rect.x + (rect.width - text_width) / 2;
    let origin_y = rect.y + (rect.height - GLYPH_HEIGHT * scale) / 2;
    for (index, character) in text.chars().enumerate() {
        let Some(glyph) = glyph(character) else {
            continue;
        };
        let glyph_x = origin_x + index as i32 * (GLYPH_WIDTH + GLYPH_GAP) * scale;
        for (row, bits) in glyph.iter().enumerate() {
            for column in 0..GLYPH_WIDTH {
                if bits & (1 << (GLYPH_WIDTH - 1 - column)) != 0 {
                    fill_rect(
                        buffer,
                        width,
                        height,
                        glyph_x + column * scale,
                        origin_y + row as i32 * scale,
                        scale,
                        scale,
                        color,
                    );
                }
            }
        }
    }
}

/// 5x7 glyph rows, most significant bit leftmost.
#[rustfmt::skip]
fn glyph(character: char) -> Option<[u8; GLYPH_HEIGHT as usize]> {
    match character {
        '0' => Some([0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110]),
        '1' => Some([0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110]),
        '2' => Some([0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111]),
        '3' => Some([0b11111, 0b00010, 0b00100, 0b00010, 0b00001, 0b10001, 0b01110]),
        '4' => Some([0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010]),
        '5' => Some([0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110]),
        '6' => Some([0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110]),
        '7' => Some([0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000]),
        '8' => Some([0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110]),
        '9' => Some([0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100]),
        '*' => Some([0b00000, 0b10101, 0b01110, 0b11111, 0b01110, 0b10101, 0b00000]),
        '#' => Some([0b01010, 0b01010, 0b11111, 0b01010, 0b11111, 0b01010, 0b01010]),
        'K' => Some([0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001]),
        'L' => Some([0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111]),
        'O' => Some([0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110]),
        'R' => Some([0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001]),
        // Solid triangles: a thin chevron disappears next to the digit keys.
        '<' => Some([0b00010, 0b00110, 0b01110, 0b11110, 0b01110, 0b00110, 0b00010]),
        '>' => Some([0b01000, 0b01100, 0b01110, 0b01111, 0b01110, 0b01100, 0b01000]),
        '^' => Some([0b00100, 0b01110, 0b11111, 0b00100, 0b00100, 0b00100, 0b00000]),
        'v' => Some([0b00000, 0b00100, 0b00100, 0b00100, 0b11111, 0b01110, 0b00100]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_KEYS: u32 = (1 << 21) - 1;

    #[test]
    fn pointer_key_tracks_the_button_under_the_pointer() {
        let mut hold = KeypadHold::default();
        assert_eq!(hold.held(), None);

        hold.set(Some(KEY_OK));
        // Repeating the same target must not look like a new press: the frame
        // mask keeps the bit set the whole time.
        hold.set(Some(KEY_OK));
        assert_eq!(hold.held(), Some(KEY_OK));

        // Dragging to another button replaces the key rather than stacking.
        hold.set(Some(KEY_LEFT));
        assert_eq!(hold.held(), Some(KEY_LEFT));

        hold.clear();
        assert_eq!(hold.held(), None);
    }

    #[test]
    fn every_guest_key_appears_once() {
        let mut keys: Vec<u8> = BUTTONS
            .iter()
            .flatten()
            .filter_map(|button| button.as_ref().map(|button| button.key))
            .collect();
        keys.sort_unstable();
        let expected: Vec<u8> = (0..=20).filter(|key| !matches!(key, 10 | 11)).collect();
        assert_eq!(keys, expected);
    }

    #[test]
    fn button_centres_hit_their_own_key() {
        let layout = Layout::new(240, 400);
        for (row, row_buttons) in BUTTONS.iter().enumerate() {
            for (column, button) in row_buttons.iter().enumerate() {
                let Some(button) = button else {
                    continue;
                };
                let rect = layout.button_rect(row, column).unwrap();
                let hit = layout
                    .button_at(rect.x + rect.width / 2, rect.y + rect.height / 2)
                    .expect("button centre must hit");
                assert_eq!(hit.key, button.key, "row {row} column {column}");
            }
        }
    }

    #[test]
    fn down_row_is_a_single_key_with_empty_cells() {
        let layout = Layout::new(240, 400);
        let down = layout.button_rect(2, 1).unwrap();
        assert_eq!(down.width, layout.button_rect(0, 0).unwrap().width);
        assert_eq!(
            layout
                .button_at(down.x + down.width / 2, down.y + down.height / 2)
                .unwrap()
                .key,
            KEY_DOWN
        );
        // The call and hang-up cells stay empty: the grid keeps their
        // rectangles, but neither drawing nor hit testing fills them.
        for column in [0, 2] {
            let cell = layout.button_rect(2, column).unwrap();
            assert_eq!(cell.width, down.width);
            assert_eq!(
                layout.button_at(cell.x + cell.width / 2, cell.y + cell.height / 2),
                None
            );
        }
    }

    #[test]
    fn game_area_margins_and_gaps_do_not_hit() {
        let layout = Layout::new(240, 400);
        assert_eq!(layout.button_at(120, 399), None);
        assert_eq!(layout.button_at(0, 500), None);
        let first = layout.button_rect(0, 0).unwrap();
        let second = layout.button_rect(0, 1).unwrap();
        assert_eq!(layout.button_at(second.x - 1, first.y + 1), None);
    }

    #[test]
    fn draw_leaves_the_guest_area_untouched() {
        let canvas = Layout::canvas_height(240, 400);
        let mut frame = vec![0x0012_3456; 240 * canvas as usize];
        draw(&mut frame, 240, canvas, 240, 400, ALL_KEYS);
        assert!(frame[..240 * 400].iter().all(|&pixel| pixel == 0x0012_3456));
    }

    #[test]
    fn draw_uses_every_pressed_accent() {
        let canvas = Layout::canvas_height(240, 400);
        let mut frame = vec![0; 240 * canvas as usize];
        draw(&mut frame, 240, canvas, 240, 400, ALL_KEYS);
        for color in [
            COLOR_SOFT_PRESSED,
            COLOR_OK_PRESSED,
            COLOR_DPAD_PRESSED,
            COLOR_DIGIT_PRESSED,
            COLOR_SYMBOL_PRESSED,
        ] {
            assert!(frame.contains(&color), "missing accent {color:08X}");
        }
    }

    #[test]
    fn idle_labels_use_group_colors() {
        let canvas = Layout::canvas_height(240, 400);
        let mut frame = vec![0; 240 * canvas as usize];
        draw(&mut frame, 240, canvas, 240, 400, 0);
        for color in [
            COLOR_LABEL_DIGIT,
            COLOR_LABEL_SOFT,
            COLOR_LABEL_DPAD,
            COLOR_LABEL_OK,
            COLOR_LABEL_SYMBOL,
        ] {
            assert!(frame.contains(&color), "missing idle label {color:08X}");
        }
    }

    #[test]
    fn empty_down_row_cells_stay_panel_colored() {
        let canvas = Layout::canvas_height(240, 400);
        let mut frame = vec![0; 240 * canvas as usize];
        draw(&mut frame, 240, canvas, 240, 400, 0);
        let layout = Layout::new(240, 400);
        for column in [0, 2] {
            let cell = layout.button_rect(2, column).unwrap();
            for y in cell.y..cell.y + cell.height {
                for x in cell.x..cell.x + cell.width {
                    assert_eq!(
                        frame[y as usize * 240 + x as usize],
                        COLOR_PANEL,
                        "empty cell {column} painted at {x},{y}"
                    );
                }
            }
        }
    }

    #[test]
    fn dock_edge_is_marked() {
        let canvas = Layout::canvas_height(240, 400);
        let mut frame = vec![0; 240 * canvas as usize];
        draw(&mut frame, 240, canvas, 240, 400, 0);
        assert_eq!(frame[400 * 240], COLOR_PANEL_RULE);
        assert_eq!(frame[401 * 240], COLOR_PANEL_INNER_SHADOW);
    }

    #[test]
    fn tiny_or_short_buffers_are_ignored() {
        let mut short = vec![0x0012_3456; 4];
        draw(
            &mut short,
            240,
            Layout::canvas_height(240, 400),
            240,
            400,
            ALL_KEYS,
        );
        assert!(short.iter().all(|&pixel| pixel == 0x0012_3456));

        let mut empty = Vec::new();
        draw(&mut empty, 0, 0, 0, 0, ALL_KEYS);
        assert!(empty.is_empty());
    }

    #[test]
    fn portrait_canvases_keep_chips_proportional_and_centred() {
        for (width, display_height) in [(240, 400), (320, 480)] {
            let layout = Layout::new(width, display_height);
            let first = layout.button_rect(0, 0).unwrap();
            let last = layout.button_rect(0, COLUMNS - 1).unwrap();
            assert!(
                first.width <= first.height * MAX_CHIP_ASPECT / MAX_CHIP_ASPECT_DIVISOR + 1,
                "{width}px canvas produced a flat {}x{} chip",
                first.width,
                first.height
            );
            let right_gap = width as i32 - (last.x + last.width);
            assert!(
                (first.x - right_gap).abs() <= 2,
                "{width}px canvas grid is off-centre: {} vs {right_gap}",
                first.x
            );
        }
    }

    #[test]
    fn dock_height_is_stable_across_typical_sizes() {
        for (width, display_height) in [(160, 240), (240, 400), (240, 320)] {
            let dock = Layout::dock_height(width, display_height);
            assert!(dock >= 150, "{width}x{display_height} dock {dock}");
            assert!(
                dock <= display_height,
                "{width}x{display_height} dock {dock} must not dominate the screen"
            );
            assert_eq!(
                Layout::canvas_height(width, display_height),
                display_height + dock
            );
        }
    }

    #[test]
    fn landscape_uses_side_rails_and_centres_the_guest() {
        let layout = Layout::new(400, 240);
        assert!(layout.is_landscape());
        // The guest screen is centred: the left rail is narrower than the
        // guest width, and the canvas is wider than the guest.
        assert!(layout.guest_x() > 0);
        assert!(layout.width() > 400);
        // Canvas height equals the guest height (no dock below).
        assert_eq!(Layout::canvas_height(400, 240), 240);
        // Every landscape key hits its own centre.
        for (row, row_buttons) in LANDSCAPE_LEFT.iter().enumerate() {
            for (column, button) in row_buttons.iter().enumerate() {
                let Some(button) = button else {
                    continue;
                };
                let rect = layout.landscape_left_rect(row, column).unwrap();
                let hit = layout
                    .button_at(rect.x + rect.width / 2, rect.y + rect.height / 2)
                    .expect("left rail centre must hit");
                assert_eq!(hit.key, button.key, "left rail {row} {column}");
            }
        }
        for (row, row_buttons) in LANDSCAPE_RIGHT.iter().enumerate() {
            for (column, button) in row_buttons.iter().enumerate() {
                let Some(button) = button else {
                    continue;
                };
                let rect = layout.landscape_right_rect(row, column).unwrap();
                let hit = layout
                    .button_at(rect.x + rect.width / 2, rect.y + rect.height / 2)
                    .expect("right rail centre must hit");
                assert_eq!(hit.key, button.key, "right rail {row} {column}");
            }
        }
    }

    #[test]
    fn landscape_rails_are_vertically_centred() {
        for (width, height) in [(400, 240), (320, 240)] {
            let layout = Layout::new(width, height);
            for (rail, used_rows, top_rect, bottom_rect) in [
                (
                    "left",
                    rail_used_rows(&LANDSCAPE_LEFT),
                    layout.landscape_left_rect(0, 0).unwrap(),
                    layout
                        .landscape_left_rect((rail_used_rows(&LANDSCAPE_LEFT) - 1) as usize, 1)
                        .unwrap(),
                ),
                (
                    "right",
                    rail_used_rows(&LANDSCAPE_RIGHT),
                    layout.landscape_right_rect(0, 0).unwrap(),
                    layout
                        .landscape_right_rect((rail_used_rows(&LANDSCAPE_RIGHT) - 1) as usize, 0)
                        .unwrap(),
                ),
            ] {
                assert!(used_rows > 0);
                let gap_above = top_rect.y;
                let gap_below = height as i32 - (bottom_rect.y + bottom_rect.height);
                assert!(
                    (gap_above - gap_below).abs() <= 1,
                    "{width}x{height} {rail} rail off-centre: {gap_above} above vs {gap_below} below"
                );
                assert!(gap_above >= layout.margin);
            }
            // The left rail uses three rows and the right four; the left one
            // must not start at the top edge just because its fourth row is
            // empty.
            let left_top = layout.landscape_left_rect(0, 0).unwrap().y;
            let right_top = layout.landscape_right_rect(0, 0).unwrap().y;
            assert!(
                left_top > right_top,
                "{width}x{height}: left rail should float lower than the full-height right rail"
            );
        }
    }

    #[test]
    fn orientation_override_follows_the_host_display() {
        // A portrait game on a landscape phone: side rails around the 240x400
        // guest instead of a dock below it.
        let rails = Layout::with_orientation(240, 400, KeypadOrientation::Landscape);
        assert!(rails.is_landscape());
        let (canvas_width, canvas_height) = rails.canvas_size();
        assert!(canvas_width > canvas_height);
        assert!(rails.guest_x() > 0);
        assert_eq!(canvas_height, 400);
        // The left rail's OK button answers a hit at its centre.
        let ok = rails.landscape_left_rect(1, 1).unwrap();
        assert_eq!(
            rails
                .button_at(ok.x + ok.width / 2, ok.y + ok.height / 2)
                .map(|button| button.key),
            Some(KEY_OK)
        );

        // A landscape game on a portrait phone: the dock sits below instead.
        let dock = Layout::with_orientation(400, 240, KeypadOrientation::Portrait);
        assert!(!dock.is_landscape());
        assert_eq!(dock.guest_x(), 0);
        let (canvas_width, canvas_height) = dock.canvas_size();
        assert_eq!(canvas_width, 400);
        assert!(canvas_height > 240);
        let first = dock.button_rect(0, 0).unwrap();
        assert_eq!(
            dock.button_at(first.x + first.width / 2, first.y + first.height / 2)
                .map(|button| button.key),
            Some(KEY_LEFT_SOFT)
        );

        // Auto still follows the guest aspect ratio.
        assert_eq!(
            Layout::with_orientation(240, 400, KeypadOrientation::Auto),
            Layout::new(240, 400)
        );
        assert_eq!(
            Layout::with_orientation(400, 240, KeypadOrientation::Auto),
            Layout::new(400, 240)
        );
    }

    #[test]
    fn landscape_guest_area_is_empty_of_keys() {
        let layout = Layout::new(400, 240);
        // A point in the middle of the guest screen is not a keypad hit.
        let mid_x = layout.guest_x() + layout.guest_width / 2;
        assert_eq!(layout.button_at(mid_x, 120), None);
        assert!(!layout.in_keypad_area(mid_x, 120));
        // A point inside the left rail is in the keypad area.
        assert!(layout.in_keypad_area(2, 120));
        // A point inside the right rail is in the keypad area.
        assert!(layout.in_keypad_area(layout.width() - 2, 120));
    }

    #[test]
    fn landscape_draw_fills_rails_and_leaves_guest_clear() {
        let (guest_w, guest_h) = (400u32, 240u32);
        let canvas_w = Layout::canvas_width(guest_w, guest_h);
        let canvas_h = Layout::canvas_height(guest_w, guest_h);
        let mut frame = vec![0x0055_6677; canvas_w as usize * canvas_h as usize];
        draw(&mut frame, canvas_w, canvas_h, guest_w, guest_h, ALL_KEYS);
        let layout = Layout::new(guest_w, guest_h);
        // The guest area must still hold the sentinel (untouched).
        for y in [0, 120, 239] {
            for x in [
                layout.guest_x(),
                layout.guest_x() + layout.guest_width / 2,
                layout.guest_x() + layout.guest_width - 1,
            ] {
                assert_eq!(
                    frame[y as usize * canvas_w as usize + x as usize],
                    0x0055_6677,
                    "guest pixel {x},{y} was overwritten"
                );
            }
        }
        // The rails are painted panel color (not sentinel) somewhere.
        let left_pixel = frame[120 * canvas_w as usize + 1];
        assert_eq!(left_pixel, COLOR_PANEL, "left rail not painted");
        let right_pixel = frame[120 * canvas_w as usize + (canvas_w - 1) as usize];
        assert_eq!(right_pixel, COLOR_PANEL, "right rail not painted");
    }

    #[test]
    fn draw_with_orientation_follows_a_landscape_host() {
        // A portrait guest on a landscape host still gets the side rails.
        let (guest_w, guest_h) = (240u32, 320u32);
        let layout = Layout::with_orientation(guest_w, guest_h, KeypadOrientation::Landscape);
        let (canvas_w, canvas_h) = layout.canvas_size();
        assert!(canvas_w > guest_w);
        let sentinel = 0x0055_6677u32;
        let mut frame = vec![sentinel; canvas_w as usize * canvas_h as usize];
        draw_with_orientation(
            &mut frame,
            canvas_w,
            canvas_h,
            guest_w,
            guest_h,
            KeypadOrientation::Landscape,
            0u32,
        );
        let gx = layout.guest_x() as usize;
        let gy = layout.guest_y() as usize;
        for y in [gy, gy + guest_h as usize / 2, gy + guest_h as usize - 1] {
            for x in [gx, gx + guest_w as usize / 2, gx + guest_w as usize - 1] {
                assert_eq!(
                    frame[y * canvas_w as usize + x],
                    sentinel,
                    "guest pixel {x},{y} was overwritten"
                );
            }
        }
        let mid = canvas_h as usize / 2;
        assert_eq!(
            frame[mid * canvas_w as usize + 1],
            COLOR_PANEL,
            "left rail not painted"
        );
        assert_eq!(
            frame[mid * canvas_w as usize + canvas_w as usize - 1],
            COLOR_PANEL,
            "right rail not painted"
        );
    }
}
