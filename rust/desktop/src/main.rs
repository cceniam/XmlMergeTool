#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
extern crate gpui_kit as gpui;
mod controls;
mod desk;
mod dialogs;
mod drag;
mod grid;
mod jobs;
mod live;
mod palette;
mod preferences;
mod review;
mod smoke;
#[cfg(windows)]
mod windows_output;

use desk::Desk;
use gpui_kit::*;
use preferences::Preferences;
use smoke::Smoke;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

actions!(
    xml_merge,
    [
        OpenXml,
        MergeChecked,
        FindSuite,
        CloseWindow,
        ShowSettings,
        About,
        ExportExcel,
        Quit
    ]
);

fn bind(cx: &mut App) {
    let keys = if cfg!(target_os = "macos") {
        [
            "cmd-o",
            "cmd-f",
            "cmd-enter",
            "cmd-shift-e",
            "cmd-,",
            "cmd-w",
            "cmd-q",
        ]
    } else {
        [
            "ctrl-o",
            "ctrl-f",
            "ctrl-enter",
            "ctrl-shift-e",
            "ctrl-,",
            "ctrl-w",
            "ctrl-q",
        ]
    };
    cx.bind_keys([
        KeyBinding::new(keys[0], OpenXml, None),
        KeyBinding::new(keys[1], FindSuite, None),
        KeyBinding::new(keys[2], MergeChecked, None),
        KeyBinding::new(keys[3], ExportExcel, None),
        KeyBinding::new(keys[4], ShowSettings, None),
        KeyBinding::new(keys[5], CloseWindow, None),
        KeyBinding::new(keys[6], Quit, None),
    ]);
    #[cfg(target_os = "macos")]
    cx.set_menus(vec![
        Menu {
            disabled: false,
            name: "XML Merge".into(),
            items: vec![
                MenuItem::action("关于 Robot XML Merge", About),
                MenuItem::action("报告设置…", ShowSettings),
                MenuItem::separator(),
                MenuItem::action("退出", Quit),
            ],
        },
        Menu {
            disabled: false,
            name: "文件".into(),
            items: vec![
                MenuItem::action("打开 XML…", OpenXml),
                MenuItem::action("合并勾选套件", MergeChecked),
                MenuItem::action("导出 Excel…", ExportExcel),
                MenuItem::separator(),
                MenuItem::action("关闭窗口", CloseWindow),
            ],
        },
        Menu {
            disabled: false,
            name: "编辑".into(),
            items: vec![MenuItem::action("搜索套件", FindSuite)],
        },
    ]);
}

fn main() -> ExitCode {
    let mut paths = std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    #[cfg(windows)]
    if paths
        .first()
        .is_some_and(|p| p.as_os_str() == windows_output::WRITER_ARG)
    {
        return windows_output::run_writer(&paths);
    }
    let watch = paths.first().is_some_and(|p| p.as_os_str() == "--watch");
    if watch {
        paths.remove(0);
    }
    let test = paths
        .first()
        .is_some_and(|p| p.as_os_str() == "--smoke-test");
    let success = Arc::new(AtomicBool::new(!test));
    let smoke = if test {
        if paths.len() != 3 {
            return ExitCode::from(2);
        }
        let dir = paths.pop().unwrap();
        paths.remove(0);
        match Smoke::new(&paths[0], &dir, success.clone()) {
            Ok(smoke) => Some(smoke),
            Err(e) => {
                eprintln!("{e:#}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };
    let driver = cfg!(all(debug_assertions, feature = "ui-driver"))
        && std::env::var_os("GPUI_KIT_DRIVER").is_some();
    let mut prefs = Preferences::load(test || driver);
    if driver && let Some(temp) = std::env::var_os("XML_MERGE_TEST_OUTPUT") {
        prefs.output = temp.into();
    }
    if let Some(test) = &smoke {
        prefs.output = test.dir.clone();
    }
    let launched = success.clone();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            gpui_kit::component::set_locale("zh-CN");
            bind(cx);
            palette::apply(prefs.dark, None, cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let available = cx
                .primary_display()
                .map(|d| d.bounds().size)
                .unwrap_or_else(|| size(px(1440.), px(900.)));
            let bounds = Bounds::centered(
                None,
                size(
                    (available.width - px(50.)).clamp(px(940.), px(1300.)),
                    (available.height - px(95.)).clamp(px(590.), px(790.)),
                ),
                cx,
            );
            let open = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(940.), px(590.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Robot XML Merge Tool".into()),
                        ..Default::default()
                    }),
                    focus: !test,
                    show: true,
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    window.set_window_title("Robot XML Merge Tool");
                    cx.new(|cx| Desk::new(window, cx, prefs, smoke))
                },
            );
            cx.spawn(async move |cx| match open.await {
                Ok((handle, view)) => {
                    let _ = handle.update(cx, |_, window, cx| {
                        if !test && !driver {
                            cx.activate(true);
                        }
                        view.update(cx, |desk, cx| {
                            if watch {
                                desk.drop_live(paths, window, cx);
                            } else {
                                if !paths.is_empty() {
                                    desk.prefs.live.visible = false;
                                    desk.load(paths, window, cx);
                                }
                                if !desk.prefs.live.empty() {
                                    desk.sync_live(window, cx);
                                }
                            }
                        });
                    });
                }
                Err(error) => {
                    eprintln!("打开窗口失败: {error:#}");
                    launched.store(false, Ordering::SeqCst);
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    if success.load(Ordering::SeqCst) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests;
