//! Interactive virtual phone keypad shared by the standalone frontend and the
//! libretro core.
//!
//! The keypad is a phone-shaped 3x7 grid drawn below the guest screen. It
//! exposes exactly the eighteen guest keys the Coolbar ABI defines: digits
//! 0-9, left/right soft keys, OK, the four directions, and `*`/`#`. The guest
//! has no separate call or hang-up key codes, so those two cells of the
//! down-arrow row stay empty rather than holding invented buttons.
//!
//! Rendering and hit testing use the same [`Layout`], which keeps the
//! standalone window and the libretro framebuffer geometry in lockstep.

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

/// Number of keypad columns.
pub const COLUMNS: usize = 3;
/// Number of keypad rows.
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

/// Edge transitions produced by [`KeypadHold::update`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeypadTransition {
    /// Key released this frame, if the held button changed or lifted.
    pub release: Option<u8>,
    /// Key to press this frame. Repeats while the button stays held so it
    /// survives frontends that rewrite every guest key on each poll.
    pub press: Option<u8>,
}

/// Tracks which keypad button is held and yields press/release edges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeypadHold {
    held: Option<u8>,
}

impl KeypadHold {
    /// Key currently held by the keypad.
    pub fn held(&self) -> Option<u8> {
        self.held
    }

    /// Apply the current hit target and return this frame's edges.
    ///
    /// `press` is returned on every frame the target stays set, because both
    /// frontends rewrite all guest keys from their other input sources first.
    pub fn update(&mut self, target: Option<u8>) -> KeypadTransition {
        let release = if self.held != target { self.held } else { None };
        self.held = target;
        KeypadTransition {
            release,
            press: target,
        }
    }

    /// Clear the held key and return it for an explicit release.
    pub fn clear(&mut self) -> Option<u8> {
        self.held.take()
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

/// Largest chip width-to-height ratio. Without this cap a 400 px wide
/// landscape canvas turns the chips into flat bars; capping them centres the
/// grid and keeps the keys close to phone proportions.
const MAX_CHIP_ASPECT: i32 = 7; // 7/2 = 3.5
/// Divisor paired with [`MAX_CHIP_ASPECT`].
const MAX_CHIP_ASPECT_DIVISOR: i32 = 2;

/// Resolved keypad geometry for one canvas width and guest-screen height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    width: i32,
    dock_y: i32,
    dock_height: i32,
    margin: i32,
    gap: i32,
    origin_x: i32,
    key_width: i32,
    key_height: i32,
}

impl Layout {
    /// Build the layout for a canvas of `width` pixels with the guest screen
    /// occupying everything above `dock_y`.
    pub fn new(width: u32, dock_y: u32) -> Self {
        let metrics = Metrics::for_width(width);
        // Never let the dock grow taller than the guest screen it sits under.
        // Landscape titles are wider, which would otherwise produce 40 px keys
        // and a dock taller than the game itself.
        let available = dock_y as i32 - 2 * metrics.margin - (ROWS as i32 - 1) * metrics.gap;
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
            width: width.max(3) as i32,
            dock_y: dock_y as i32,
            dock_height,
            margin: metrics.margin,
            gap: metrics.gap,
            origin_x: ((width.max(3) as i32 - grid_width) / 2).max(metrics.margin),
            key_width,
            key_height,
        }
    }

    /// Height of the keypad dock for a canvas `width` and guest height.
    pub fn dock_height(width: u32, display_height: u32) -> u32 {
        Self::new(width, display_height).height().max(1) as u32
    }

    /// Canvas height that fits the guest screen plus the keypad dock.
    pub fn canvas_height(width: u32, display_height: u32) -> u32 {
        display_height.saturating_add(Self::dock_height(width, display_height))
    }

    /// Top edge of the dock in canvas coordinates.
    pub fn dock_y(&self) -> i32 {
        self.dock_y
    }

    /// Dock height in pixels.
    pub fn height(&self) -> i32 {
        self.dock_height
    }

    /// Rectangle occupied by the button at `row`/`column`.
    pub fn button_rect(&self, row: usize, column: usize) -> Option<Rect> {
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

    /// Resolve a canvas point to the button under it, if any.
    pub fn button_at(&self, x: i32, y: i32) -> Option<KeypadButton> {
        if y < self.dock_y || y >= self.dock_y + self.dock_height {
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

    /// Width of the canvas this layout was built for.
    pub fn width(&self) -> i32 {
        self.width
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

/// Draw the keypad into `buffer`, which must hold `width * canvas_height`
/// XRGB8888 pixels. `dock_y` is the guest screen height; pixels above it are
/// left untouched so the game view stays intact.
pub fn draw(buffer: &mut [u32], width: u32, canvas_height: u32, dock_y: u32, held: u32) {
    let Some(expected) = (width as usize).checked_mul(canvas_height as usize) else {
        return;
    };
    if width == 0 || canvas_height == 0 || buffer.len() < expected {
        return;
    }

    let layout = Layout::new(width, dock_y);
    let width_i32 = width as i32;
    let canvas_height_i32 = canvas_height as i32;

    fill_rect(
        buffer,
        width_i32,
        canvas_height_i32,
        0,
        layout.dock_y,
        width_i32,
        layout.dock_height,
        COLOR_PANEL,
    );
    // A light rule plus a dark line under it makes the dock read as a recess
    // cut below the screen instead of a flat band.
    fill_rect(
        buffer,
        width_i32,
        canvas_height_i32,
        0,
        layout.dock_y,
        width_i32,
        1,
        COLOR_PANEL_RULE,
    );
    fill_rect(
        buffer,
        width_i32,
        canvas_height_i32,
        0,
        layout.dock_y + 1,
        width_i32,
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
                width_i32,
                canvas_height_i32,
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
    fn held_key_is_reapplied_every_frame_and_released_once() {
        let mut hold = KeypadHold::default();
        assert_eq!(
            hold.update(Some(KEY_OK)),
            KeypadTransition {
                release: None,
                press: Some(KEY_OK)
            }
        );
        // The press repeats so a keyboard pass that clears every key cannot
        // swallow the held button.
        assert_eq!(
            hold.update(Some(KEY_OK)),
            KeypadTransition {
                release: None,
                press: Some(KEY_OK)
            }
        );
        assert_eq!(
            hold.update(Some(KEY_LEFT)),
            KeypadTransition {
                release: Some(KEY_OK),
                press: Some(KEY_LEFT)
            }
        );
        assert_eq!(
            hold.update(None),
            KeypadTransition {
                release: Some(KEY_LEFT),
                press: None
            }
        );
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
        draw(&mut frame, 240, canvas, 400, ALL_KEYS);
        assert!(frame[..240 * 400].iter().all(|&pixel| pixel == 0x0012_3456));
    }

    #[test]
    fn draw_uses_every_pressed_accent() {
        let canvas = Layout::canvas_height(240, 400);
        let mut frame = vec![0; 240 * canvas as usize];
        draw(&mut frame, 240, canvas, 400, ALL_KEYS);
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
        draw(&mut frame, 240, canvas, 400, 0);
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
        draw(&mut frame, 240, canvas, 400, 0);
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
        draw(&mut frame, 240, canvas, 400, 0);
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
            400,
            ALL_KEYS,
        );
        assert!(short.iter().all(|&pixel| pixel == 0x0012_3456));

        let mut empty = Vec::new();
        draw(&mut empty, 0, 0, 0, ALL_KEYS);
        assert!(empty.is_empty());
    }

    #[test]
    fn wide_canvases_keep_chips_proportional_and_centred() {
        for (width, display_height) in [(240, 400), (400, 240)] {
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
        for (width, display_height) in [(160, 240), (240, 400), (400, 240)] {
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
}
