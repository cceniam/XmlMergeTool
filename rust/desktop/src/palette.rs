use gpui_kit::{
    component::{ActiveTheme, Theme, ThemeMode},
    *,
};

pub fn apply(dark: Option<bool>, window: Option<&mut Window>, cx: &mut App) {
    if let Some(dark) = dark {
        Theme::change(
            if dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            },
            window,
            cx,
        );
    }
    Theme::update(cx, |t| {
        let dark = t.is_dark();
        t.font_size = px(15.);
        t.radius = px(6.);
        t.radius_lg = px(10.);
        t.colors.primary = rgb(if dark { 0x80adff } else { 0x245cce }).into();
        t.colors.primary_foreground = rgb(if dark { 0x0c1b30 } else { 0xffffff }).into();
        t.colors.border = rgb(if dark { 0x343b46 } else { 0xe0e5ec }).into();
        t.colors.muted_foreground = rgb(if dark { 0xa4acbc } else { 0x607087 }).into();
        t.colors.background = rgb(if dark { 0x1c2027 } else { 0xffffff }).into();
        t.colors.primary_hover = rgb(if dark { 0x9bbdff } else { 0x194ebc }).into();
        t.colors.primary_active = rgb(if dark { 0x6799f5 } else { 0x154197 }).into();
        t.colors.ring = t.colors.primary;
        t.colors.button_primary = t.colors.primary;
        t.colors.button_primary_hover = t.colors.primary_hover;
        t.colors.button_primary_active = t.colors.primary_active;
        t.colors.button_primary_foreground = t.colors.primary_foreground;
        t.colors.table = t.colors.background;
        t.colors.table_head = rgb(if dark { 0x242a33 } else { 0xf5f7fa }).into();
        t.colors.table_head_foreground = rgb(if dark { 0xd7dfed } else { 0x45546b }).into();
        t.colors.table_hover = rgb(if dark { 0x2b3546 } else { 0xf1f6ff }).into();
        t.colors.table_active = rgb(if dark { 0x2b4668 } else { 0xdeeaff }).into();
        t.colors.table_active_border = rgb(if dark { 0x5382c2 } else { 0x89acf2 }).into();
        t.colors.table_row_border = rgb(if dark { 0x343c46 } else { 0xe9edf3 }).into();
        t.colors.foreground = rgb(if dark { 0xe7ecf4 } else { 0x192337 }).into();
    });
}
pub fn accent(cx: &App) -> Hsla {
    cx.theme().primary
}
pub fn surface(cx: &App) -> Hsla {
    rgb(if cx.theme().is_dark() {
        0x171b21
    } else {
        0xf5f7fa
    })
    .into()
}
pub fn tinted(cx: &App) -> Hsla {
    rgb(if cx.theme().is_dark() {
        0x253450
    } else {
        0xeaf1ff
    })
    .into()
}
pub fn status(status: &str, cx: &App) -> Hsla {
    let (light, dark) = match status {
        "PASS" => (0x147551, 0x62d6ac),
        "FAIL" => (0xb4313c, 0xff9098),
        "SKIP" => (0x976003, 0xf0bd66),
        _ => return cx.theme().muted_foreground,
    };
    rgb(if cx.theme().is_dark() { dark } else { light }).into()
}
