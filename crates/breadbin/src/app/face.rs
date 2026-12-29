//! The files on one side of the window. Both sides have the same properties.

use slint::{ModelRc, SharedString};

use crate::{Column, Files, Gone};

pub struct Face<'a> {
    pub window: &'a Files,
    pub right: bool,
}

macro_rules! both {
    ($($left:ident, $right:ident, ($($name:ident: $kind:ty)?) -> $gives:ty;)*) => {
        impl Face<'_> {
            $(pub fn $left(&self $(, $name: $kind)?) -> $gives {
                if self.right {
                    self.window.$right($($name)?)
                } else {
                    self.window.$left($($name)?)
                }
            })*
        }
    };
}

both! {
    set_title_left, set_b_title, (value: SharedString) -> ();
    set_columns, set_b_columns, (value: ModelRc<Column>) -> ();
    set_fixed, set_b_fixed, (value: f32) -> ();
    set_grid, set_b_grid, (value: bool) -> ();
    set_empty, set_b_empty, (value: SharedString) -> ();
    set_current, set_b_current, (value: i32) -> ();
    set_before, set_b_before, (value: ModelRc<Gone>) -> ();
    set_leaving, set_b_leaving, (value: bool) -> ();
    set_glows, set_b_glows, (value: bool) -> ();
    set_entering, set_b_entering, (value: bool) -> ();
    set_enter_x, set_b_enter_x, (value: f32) -> ();
    set_enter_y, set_b_enter_y, (value: f32) -> ();
    set_sliding, set_b_sliding, (value: bool) -> ();
    set_gone, set_b_gone, (value: ModelRc<Gone>) -> ();
    get_stays, get_b_stays, () -> f32;
    get_glow, get_b_glow, () -> f32;
    get_entered, get_b_entered, () -> f32;
    get_settled, get_b_settled, () -> f32;
    get_first, get_b_first, () -> i32;
    get_seen, get_b_seen, () -> i32;
    get_across, get_b_across, () -> i32;
    get_page, get_b_page, () -> i32;
    get_grid, get_b_grid, () -> bool;
    get_columns, get_b_columns, () -> ModelRc<Column>;
    get_fixed, get_b_fixed, () -> f32;
    invoke_remember, invoke_b_remember, () -> ();
    invoke_reveal, invoke_b_reveal, (index: i32) -> ();
    invoke_to_top, invoke_b_to_top, () -> ();
}
