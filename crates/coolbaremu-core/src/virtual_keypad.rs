//! Interactive virtual phone keypad shared by the standalone frontend and the
//! libretro core.
//!
//! The keypad is a phone-shaped 3x6 grid drawn below the guest screen. It
//! exposes exactly the eighteen guest keys the Coolbar ABI defines: digits
//! 0-9, left/right soft keys, OK, the four directions, and `*`/`#`. The guest
//! has no separate call/hang-up key codes, so no buttons are invented for
//! them.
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
/// right, a full-width down bar, then the three T9 digit rows and `*`/0/`#`.
pub const ROWS: usize = 7;

/// Row that draws one full-width button instead of three cells.
///
/// The reference phone puts call/down/hang-up on this row, but the guest ABI
/// has no call or hang-up codes. One wide down key keeps the layout usable
/// and avoids two permanently dead buttons.
pub const WIDE_ROW: usize = 2;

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

/// Empty cell in the grid. The wide down row only draws its centre cell, so
/// these placeholders keep the table rectangular.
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

const COLOR_PANEL: u32 = 0x0010_161C;
const COLOR_SEPARATOR: u32 = 0x0038_4354;
const COLOR_IDLE: u32 = 0x002A_3140;
const COLOR_IDLE_EDGE: u32 = 0x004C_5A70;
const COLOR_LABEL: u32 = 0x00E8_ECF2;
const COLOR_LABEL_INK: u32 = 0x0010_1820;
const COLOR_SOFT_PRESSED: u32 = 0x00FF_8800;
const COLOR_OK_PRESSED: u32 = 0x0000_EE44;
const COLOR_DPAD_PRESSED: u32 = 0x0000_DDFF;
const COLOR_DIGIT_PRESSED: u32 = 0x00FF_E040;
const COLOR_SYMBOL_PRESSED: u32 = 0x00C0_80FF;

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

/// Resolved keypad geometry for one canvas width and guest-screen height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    width: i32,
    dock_y: i32,
    dock_height: i32,
    margin: i32,
    gap: i32,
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
        let dock_height =
            2 * metrics.margin + ROWS as i32 * key_height + (ROWS as i32 - 1) * metrics.gap;
        Self {
            width: width.max(3) as i32,
            dock_y: dock_y as i32,
            dock_height,
            margin: metrics.margin,
            gap: metrics.gap,
            key_width: metrics.key_width,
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
        if row == WIDE_ROW {
            if column != 1 {
                return None;
            }
            return Some(Rect {
                x: self.margin,
                y: self.dock_y + self.margin + row as i32 * (self.key_height + self.gap),
                width: self.width - 2 * self.margin,
                height: self.key_height,
            });
        }
        Some(Rect {
            x: self.margin + column as i32 * (self.key_width + self.gap),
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
    fill_rect(
        buffer,
        width_i32,
        canvas_height_i32,
        0,
        layout.dock_y,
        width_i32,
        1,
        COLOR_SEPARATOR,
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
                accent(button.key),
            );
        }
    }
}

/// Per-group accent color used while a key is held.
fn accent(key: u8) -> u32 {
    match key {
        KEY_LEFT_SOFT | KEY_RIGHT_SOFT => COLOR_SOFT_PRESSED,
        KEY_OK => COLOR_OK_PRESSED,
        KEY_LEFT | KEY_RIGHT | KEY_UP | KEY_DOWN => COLOR_DPAD_PRESSED,
        KEY_STAR | KEY_HASH => COLOR_SYMBOL_PRESSED,
        _ => COLOR_DIGIT_PRESSED,
    }
}

fn draw_chip(
    buffer: &mut [u32],
    width: i32,
    height: i32,
    rect: Rect,
    label: &str,
    pressed: bool,
    pressed_color: u32,
) {
    if rect.width <= 0 || rect.height <= 0 {
        return;
    }
    let chamfer = (rect.height / 6).clamp(1, 3);
    fill_chamfered_rect(
        buffer,
        width,
        height,
        rect,
        chamfer,
        if pressed { pressed_color } else { COLOR_IDLE },
    );
    draw_edge(
        buffer,
        width,
        height,
        rect,
        chamfer,
        if pressed {
            COLOR_LABEL_INK
        } else {
            COLOR_IDLE_EDGE
        },
    );
    draw_text_centered(
        buffer,
        width,
        height,
        rect,
        label,
        if pressed {
            COLOR_LABEL_INK
        } else {
            COLOR_LABEL
        },
    );
}

fn fill_chamfered_rect(
    buffer: &mut [u32],
    width: i32,
    height: i32,
    rect: Rect,
    chamfer: i32,
    color: u32,
) {
    if rect.width <= 0 || rect.height <= 0 {
        return;
    }
    let chamfer = chamfer.min(rect.width / 2).min(rect.height / 2).max(0);
    for row in 0..rect.height {
        let inset = row_inset(row, rect.height, chamfer);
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

fn draw_edge(buffer: &mut [u32], width: i32, height: i32, rect: Rect, chamfer: i32, color: u32) {
    if rect.width <= 0 || rect.height <= 0 {
        return;
    }
    let chamfer = chamfer.min(rect.width / 2).min(rect.height / 2).max(0);
    for row in 0..rect.height {
        let inset = row_inset(row, rect.height, chamfer);
        let border_row = row == 0 || row == rect.height - 1;
        for column in inset..rect.width - inset {
            let border_column = column == inset || column == rect.width - inset - 1;
            if border_row || border_column {
                fill_rect(
                    buffer,
                    width,
                    height,
                    rect.x + column,
                    rect.y + row,
                    1,
                    1,
                    color,
                );
            }
        }
    }
}

fn row_inset(row: i32, rect_height: i32, chamfer: i32) -> i32 {
    if row < chamfer {
        chamfer - row
    } else if row >= rect_height - chamfer {
        row - (rect_height - chamfer - 1)
    } else {
        0
    }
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

fn draw_text_centered(
    buffer: &mut [u32],
    width: i32,
    height: i32,
    rect: Rect,
    text: &str,
    color: u32,
) {
    let scale = (rect.height / 8).max(1);
    let text_width = text.chars().count() as i32 * 4 * scale - scale;
    let origin_x = rect.x + (rect.width - text_width) / 2;
    let origin_y = rect.y + (rect.height - 6 * scale) / 2;
    for (index, character) in text.chars().enumerate() {
        let Some(glyph) = glyph(character) else {
            continue;
        };
        for (row, bits) in glyph.iter().enumerate() {
            for column in 0..3 {
                if bits & (1 << (2 - column)) != 0 {
                    fill_rect(
                        buffer,
                        width,
                        height,
                        origin_x + (index as i32 * 4 + column) * scale,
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

fn glyph(character: char) -> Option<[u8; 6]> {
    match character {
        '#' => Some([0b101, 0b111, 0b101, 0b111, 0b101, 0b000]),
        '*' => Some([0b000, 0b101, 0b010, 0b101, 0b000, 0b000]),
        '0' => Some([0b011, 0b101, 0b101, 0b101, 0b101, 0b011]),
        '1' => Some([0b010, 0b110, 0b010, 0b010, 0b010, 0b111]),
        '2' => Some([0b111, 0b001, 0b011, 0b100, 0b100, 0b111]),
        '3' => Some([0b111, 0b001, 0b011, 0b001, 0b001, 0b111]),
        '4' => Some([0b101, 0b101, 0b111, 0b001, 0b001, 0b001]),
        '5' => Some([0b111, 0b100, 0b111, 0b001, 0b001, 0b111]),
        '6' => Some([0b011, 0b100, 0b111, 0b101, 0b101, 0b011]),
        '7' => Some([0b111, 0b001, 0b010, 0b010, 0b010, 0b010]),
        '8' => Some([0b011, 0b101, 0b011, 0b101, 0b101, 0b011]),
        '9' => Some([0b011, 0b101, 0b111, 0b001, 0b001, 0b011]),
        'K' => Some([0b101, 0b101, 0b110, 0b101, 0b101, 0b101]),
        'L' => Some([0b100, 0b100, 0b100, 0b100, 0b100, 0b111]),
        'O' => Some([0b011, 0b101, 0b101, 0b101, 0b101, 0b011]),
        'R' => Some([0b110, 0b101, 0b110, 0b101, 0b101, 0b101]),
        '<' => Some([0b001, 0b010, 0b100, 0b010, 0b001, 0b000]),
        '>' => Some([0b100, 0b010, 0b001, 0b010, 0b100, 0b000]),
        '^' => Some([0b010, 0b111, 0b010, 0b010, 0b010, 0b000]),
        'v' => Some([0b000, 0b010, 0b010, 0b010, 0b111, 0b000]),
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
    fn down_row_is_one_full_width_button() {
        let layout = Layout::new(240, 400);
        let rect = layout.button_rect(WIDE_ROW, 1).unwrap();
        assert_eq!(rect.width, 240 - 2 * 6);
        assert_eq!(
            layout
                .button_at(rect.x + 2, rect.y + rect.height / 2)
                .unwrap()
                .key,
            KEY_DOWN
        );
        assert_eq!(layout.button_rect(WIDE_ROW, 0), None);
        assert_eq!(layout.button_rect(WIDE_ROW, 2), None);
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
