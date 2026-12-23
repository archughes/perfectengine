use crate::types::hud::HudState;

use sdl2::{
    pixels::Color,
    rect::Rect,
    render::Canvas,
    video::Window,
};

const LEFT: i32 = 10;
const FPS_TOP: i32 = 8;
const FPS_WIDTH: u32 = 104;
const FPS_HEIGHT: u32 = 22;
const SELECT_TOP: i32 = 36;
const SELECT_WIDTH: u32 = 300;
const SELECT_HEIGHT: u32 = 24;
const LIST_TOP: i32 = SELECT_TOP + SELECT_HEIGHT as i32;
const ROW_HEIGHT: i32 = 20;
const MAX_VISIBLE_ROWS: usize = 12;
const FONT_SCALE: i32 = 2;

pub fn draw_hud(canvas: &mut Canvas<Window>, hud: &HudState) {
    if !hud.visible {
        return;
    }

    canvas.set_draw_color(Color::RGB(13, 19, 29));
    let _ = canvas.fill_rect(Rect::new(LEFT, FPS_TOP, FPS_WIDTH, FPS_HEIGHT));
    draw_text(canvas, LEFT + 8, FPS_TOP + 6, &format!("FPS: {}", hud.fps), Color::RGB(245, 248, 252));

    canvas.set_draw_color(Color::RGB(20, 31, 45));
    let _ = canvas.fill_rect(Rect::new(
        LEFT,
        SELECT_TOP,
        SELECT_WIDTH,
        SELECT_HEIGHT,
    ));
    canvas.set_draw_color(Color::RGB(95, 139, 177));
    let _ = canvas.draw_rect(Rect::new(
        LEFT,
        SELECT_TOP,
        SELECT_WIDTH,
        SELECT_HEIGHT,
    ));

    let selected = hud.options
        .get(hud.selected_index)
        .map(String::as_str)
        .unwrap_or("NO SCENE");
    let label = format!("SCENE: {}  V", selected);
    draw_text(
        canvas,
        LEFT + 7,
        SELECT_TOP + 7,
        &label,
        Color::RGB(245, 248, 252),
    );

    if !hud.dropdown_open {
        return;
    }

    let visible_rows = hud.options.len().min(MAX_VISIBLE_ROWS);
    let list_height = (visible_rows as i32 * ROW_HEIGHT) as u32;
    canvas.set_draw_color(Color::RGB(9, 14, 22));
    let _ = canvas.fill_rect(Rect::new(
        LEFT,
        LIST_TOP,
        SELECT_WIDTH,
        list_height,
    ));
    canvas.set_draw_color(Color::RGB(95, 139, 177));
    let _ = canvas.draw_rect(Rect::new(
        LEFT,
        LIST_TOP,
        SELECT_WIDTH,
        list_height,
    ));

    for row in 0..visible_rows {
        let option_index = hud.scroll_offset + row;
        let Some(option) = hud.options.get(option_index) else {
            continue;
        };
        let row_y = LIST_TOP + row as i32 * ROW_HEIGHT;
        if option_index == hud.selected_index {
            canvas.set_draw_color(Color::RGB(38, 76, 112));
            let _ = canvas.fill_rect(Rect::new(
                LEFT + 1,
                row_y + 1,
                SELECT_WIDTH - 2,
                ROW_HEIGHT as u32 - 1,
            ));
        }
        draw_text(
            canvas,
            LEFT + 8,
            row_y + 7,
            option,
            Color::RGB(236, 242, 249),
        );
    }
}

fn draw_text(canvas: &mut Canvas<Window>, x: i32, y: i32, text: &str, color: Color) {
    let mut cursor_x = x;
    canvas.set_draw_color(color);
    for character in text.chars() {
        let rows = glyph(character);
        for (row_index, bits) in rows.iter().copied().enumerate() {
            for column in 0..3 {
                if (bits & (1 << (2 - column))) != 0 {
                    let _ = canvas.fill_rect(Rect::new(
                        cursor_x + column * FONT_SCALE,
                        y + row_index as i32 * FONT_SCALE,
                        FONT_SCALE as u32,
                        FONT_SCALE as u32,
                    ));
                }
            }
        }
        cursor_x += 4 * FONT_SCALE;
        if cursor_x > LEFT + SELECT_WIDTH as i32 - 5 {
            break;
        }
    }
}

pub(crate) fn glyph(character: char) -> [u8; 5] {
    match character.to_ascii_uppercase() {
        'A' => [2, 5, 7, 5, 5],
        'B' => [6, 5, 6, 5, 6],
        'C' => [3, 4, 4, 4, 3],
        'D' => [6, 5, 5, 5, 6],
        'E' => [7, 4, 6, 4, 7],
        'F' => [7, 4, 6, 4, 4],
        'G' => [3, 4, 5, 5, 3],
        'H' => [5, 5, 7, 5, 5],
        'I' => [7, 2, 2, 2, 7],
        'J' => [1, 1, 1, 5, 2],
        'K' => [5, 5, 6, 5, 5],
        'L' => [4, 4, 4, 4, 7],
        'M' => [5, 7, 7, 5, 5],
        'N' => [5, 7, 7, 7, 5],
        'O' => [2, 5, 5, 5, 2],
        'P' => [6, 5, 6, 4, 4],
        'Q' => [2, 5, 5, 7, 3],
        'R' => [6, 5, 6, 5, 5],
        'S' => [3, 4, 2, 1, 6],
        'T' => [7, 2, 2, 2, 2],
        'U' => [5, 5, 5, 5, 7],
        'V' => [5, 5, 5, 5, 2],
        'W' => [5, 5, 7, 7, 5],
        'X' => [5, 5, 2, 5, 5],
        'Y' => [5, 5, 2, 2, 2],
        'Z' => [7, 1, 2, 4, 7],
        '0' => [7, 5, 5, 5, 7],
        '1' => [2, 6, 2, 2, 7],
        '2' => [6, 1, 2, 4, 7],
        '3' => [6, 1, 2, 1, 6],
        '4' => [5, 5, 7, 1, 1],
        '5' => [7, 4, 6, 1, 6],
        '6' => [3, 4, 6, 5, 2],
        '7' => [7, 1, 2, 2, 2],
        '8' => [2, 5, 2, 5, 2],
        '9' => [2, 5, 3, 1, 6],
        ':' => [0, 2, 0, 2, 0],
        '.' => [0, 0, 0, 0, 2],
        '-' => [0, 0, 7, 0, 0],
        '_' => [0, 0, 0, 0, 7],
        '/' => [1, 1, 2, 4, 4],
        '>' => [4, 2, 1, 2, 4],
        '<' => [1, 2, 4, 2, 1],
        '+' => [0, 2, 7, 2, 0],
        ',' => [0, 0, 0, 2, 4],
        ';' => [0, 2, 0, 2, 4],
        '\'' => [2, 2, 0, 0, 0],
        '=' => [0, 7, 0, 7, 0],
        '[' => [6, 4, 4, 4, 6],
        ']' => [3, 1, 1, 1, 3],
        '(' => [1, 2, 2, 2, 1],
        ')' => [4, 2, 2, 2, 4],
        ' ' => [0; 5],
        _ => [7, 1, 2, 0, 2],
    }
}
