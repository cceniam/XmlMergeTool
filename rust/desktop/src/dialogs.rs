use crate::{
    Desk,
    jobs::{Done, Job},
    palette,
    preferences::Preferences,
    review::time_label,
};
use gpui_kit::{
    component::{
        ActiveTheme, IconName, Sizable, WindowExt,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        input::{Input, InputState},
        menu::{DropdownMenu, PopupMenuItem},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use xml_merge_core::Options;

fn dismiss() -> Button {
    Button::new("dismiss")
        .label("关闭")
        .on_click(|_, window, cx| window.close_dialog(cx))
}
fn path_button(id: &'static str, title: &'static str, icon: IconName, path: PathBuf) -> Button {
    Button::new(id)
        .label(title)
        .icon(icon)
        .tooltip(path.display().to_string())
        .on_click(move |_, _, cx| cx.open_with_system(&path))
}
fn copy(text: String) -> Button {
    Button::new("copy")
        .label("复制内容")
        .icon(IconName::Copy)
        .ghost()
        .on_click(move |_, window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            window.push_notification("已复制到剪贴板", cx);
        })
}
impl Desk {
    pub fn about(&self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        const NOTICES: &str = concat!(
            include_str!("../../NOTICE.txt"),
            "\n",
            include_str!("../../../cpp/ROBOT_FRAMEWORK_LICENSE.txt")
        );
        window.open_dialog(cx, |dialog, _, cx| {
            dialog
                .title(concat!("Robot XML Merge · ", env!("CARGO_PKG_VERSION")))
                .width(px(610.))
                .child("支持 Robot Framework XML schema 3 和 4，报告兼容 RF 6.1.1。")
                .child(
                    div()
                        .id("notices")
                        .mt_3()
                        .max_h(px(280.))
                        .overflow_y_scroll()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(NOTICES),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .child(copy(NOTICES.to_owned()))
                        .child(dismiss()),
                )
        });
    }
    pub fn save_file(
        &mut self,
        job: Job,
        chosen: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = match &job {
            Job::Single(_, path) | Job::Excel(_, path) => path,
            _ => return,
        };
        // The native picker checks the exact spelling it returned. Recheck
        // an adjusted extension so changing "file.txt" can't clobber file.xlsx.
        if target != chosen && target.exists() {
            let wait = window.prompt(
                PromptLevel::Warning,
                "文件已存在，是否替换？",
                Some(&target.display().to_string()),
                &["替换", "取消"],
                cx,
            );
            let batch = self.data(cx).batch.clone();
            cx.spawn_in(window, async move |this, cx| {
                if wait.await == Ok(0) {
                    let _ = this.update_in(cx, |desk, w, cx| {
                        if Arc::ptr_eq(&batch, &desk.data(cx).batch) {
                            desk.start(job, w, cx);
                        }
                    });
                }
            })
            .detach();
        } else {
            self.start(job, window, cx);
        }
    }
    pub fn error(&mut self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(smoke) = &mut self.smoke {
            smoke.fail(message);
            cx.quit();
            return;
        }
        window.open_dialog(cx, move |dialog, _, cx| {
            dialog
                .title("操作未完成")
                .width(px(530.))
                .child(
                    div()
                        .id("error-message")
                        .max_h(px(300.))
                        .overflow_y_scroll()
                        .text_sm()
                        .text_color(palette::status("FAIL", cx))
                        .child(message.clone()),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .child(copy(message.clone()))
                        .child(dismiss()),
                )
        });
    }
    pub fn issues(&self, window: &mut Window, cx: &mut Context<Self>) {
        let batch = self.data(cx).batch.clone();
        let lines = batch
            .issues
            .iter()
            .map(|issue| format!("{}\n{}", issue.file_path.display(), issue.message))
            .collect::<Vec<_>>()
            .join("\n\n");
        let owner = cx.weak_entity();
        let repaired = batch
            .issues
            .iter()
            .filter(|issue| issue.stage == "repair")
            .map(|issue| issue.file_path.clone())
            .collect::<Vec<_>>();
        window.open_dialog(cx, move |dialog, _, cx| {
            let owner = owner.clone();
            let paths = repaired.clone();
            dialog
                .title(format!("读取提示 · {} 个文件", batch.issues.len()))
                .width(px(610.))
                .child(
                    v_flex()
                        .gap_3()
                        .text_sm()
                        .child(format!(
                            "已读取 {} 个文件，{} 个文件未加载。",
                            batch.parsed_file_count, batch.failed_file_count
                        ))
                        .child(
                            div()
                                .id("file-issues")
                                .max_h(px(290.))
                                .overflow_y_scroll()
                                .p_3()
                                .rounded_md()
                                .bg(palette::surface(cx))
                                .child(lines.clone()),
                        ),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .child(copy(lines.clone()))
                        .when(!paths.is_empty(), |v| {
                            v.child(
                                Button::new("watch-repaired")
                                    .label("文件仍在写入？转到实时监听")
                                    .on_click(move |_, w, cx| {
                                        w.close_dialog(cx);
                                        let _ = owner.update(cx, |desk, cx| {
                                            desk.add_live(paths.clone(), false, w, cx)
                                        });
                                    }),
                            )
                        })
                        .child(dismiss()),
                )
        });
    }
    pub fn finished(&self, done: Done, window: &mut Window, cx: &mut Context<Self>) {
        let (title, summary, files): (&str, String, Vec<(&str, PathBuf)>) = match done {
            Done::Merged(result) => (
                "合并完成",
                format!(
                    "已合并 {} 个套件，共 {} 个候选。",
                    result.selected_count, result.candidate_count
                ),
                vec![
                    ("日志", result.log_path),
                    ("报告", result.report_path),
                    ("合并 XML", result.merged_xml_path),
                    ("冲突 CSV", result.conflict_report_path),
                ],
            ),
            Done::Excel(result) => (
                "Excel 导出完成",
                format!(
                    "已导出 {} 个套件，共 {} 条测试。",
                    result.selected_suite_count, result.test_count
                ),
                vec![("测试结果", result.output_path)],
            ),
            Done::Exported(path) => (
                "XML 导出完成",
                "已保存选中套件的完整 XML。".into(),
                vec![("合并 XML", path)],
            ),
            _ => return,
        };
        let directory = files[0].1.parent().unwrap().to_owned();
        window.open_dialog(cx, move |dialog, _, cx| {
            let mut list = v_flex()
                .gap_2()
                .child(div().mb_2().text_sm().child(summary.clone()));
            for (index, (label, path)) in files.iter().enumerate() {
                let path = path.clone();
                list = list.child(
                    h_flex()
                        .justify_between()
                        .gap_3()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .pb_1()
                        .child(div().w(px(85.)).text_sm().child(*label))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_ellipsis()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(
                                    path.file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy()
                                        .to_string(),
                                ),
                        )
                        .child(
                            Button::new(("open-result", index))
                                .ghost()
                                .small()
                                .label("打开")
                                .icon(IconName::ExternalLink)
                                .on_click(move |_, _, cx| cx.open_with_system(&path)),
                        ),
                );
            }
            dialog.title(title).width(px(580.)).child(list).footer(
                h_flex()
                    .w_full()
                    .justify_between()
                    .child(
                        path_button(
                            "open-destination",
                            "打开输出文件夹",
                            IconName::FolderOpen,
                            directory.clone(),
                        )
                        .ghost(),
                    )
                    .child(dismiss().primary()),
            )
        });
    }
    pub fn detail(&self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let data = self.data(cx);
        let batch = data.batch.clone();
        let c = &batch.candidates[i];
        let mut rows = vec![
            ("套件路径", c.suite_path.clone()),
            ("测试状态", c.status.clone()),
            ("当前勾选", if data.checked[i] { "是" } else { "否" }.into()),
            (
                "默认推荐",
                if data.recommended[i] { "是" } else { "否" }.into(),
            ),
            ("开始时间", time_label(c.suite_starttime.as_deref())),
            ("来源 XML", c.file_path.display().to_string()),
            ("测试名称", c.test_names.join("\n")),
        ];
        if let Some(path) = &c.robot_source {
            rows.insert(6, ("Robot 文件", path.clone()));
        }
        if !c.failure_reasons.is_empty() {
            rows.push(("失败原因", c.failure_reasons.join("\n\n")));
        }
        let plain = rows
            .iter()
            .map(|(k, v)| format!("{k}  {v}"))
            .collect::<Vec<_>>()
            .join("\n");
        let view = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let mut fields = v_flex()
                .id("suite-details")
                .max_h(px(380.))
                .overflow_y_scroll()
                .gap_3()
                .text_sm();
            for (label, value) in &rows {
                fields = fields.child(
                    h_flex()
                        .items_start()
                        .gap_3()
                        .child(
                            div()
                                .w(px(78.))
                                .flex_shrink_0()
                                .text_color(cx.theme().muted_foreground)
                                .child(*label),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .when(*label == "失败原因", |v| {
                                    v.text_color(palette::status("FAIL", cx))
                                })
                                .child(value.clone()),
                        ),
                );
            }
            let view = view.clone();
            let batch = batch.clone();
            dialog
                .title("套件详情")
                .width(px(670.))
                .child(fields)
                .footer(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .child(copy(plain.clone()))
                        .child(
                            Button::new("preview")
                                .primary()
                                .label("打开日志")
                                .icon(IconName::ExternalLink)
                                .on_click(move |_, w, cx| {
                                    w.close_dialog(cx);
                                    let _ = view.update(cx, |desk, cx| {
                                        if Arc::ptr_eq(&batch, &desk.data(cx).batch) {
                                            desk.start(
                                                Job::Preview(
                                                    i,
                                                    desk.prefs.output.clone(),
                                                    desk.prefs.report_options(),
                                                ),
                                                w,
                                                cx,
                                            );
                                        }
                                    });
                                }),
                        ),
                )
        });
    }
    pub fn settings(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() || window.has_active_dialog(cx) {
            return;
        }
        let parent = cx.weak_entity();
        let panel = cx.new(|cx| ReportForm::new(&self.prefs, parent, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title("报告设置")
                .width(px(640.))
                .child(panel.clone())
        });
    }
}

type Choices = &'static [(&'static str, &'static str)];
const LEVELS: Choices = &[
    ("TRACE", "TRACE"),
    ("DEBUG", "DEBUG"),
    ("INFO", "INFO"),
    ("WARN", "WARN"),
    ("NONE", "NONE"),
];
const VISIBLE: Choices = &[
    ("", "跟随阈值"),
    ("TRACE", "TRACE"),
    ("DEBUG", "DEBUG"),
    ("INFO", "INFO"),
    ("WARN", "WARN"),
];
const REMOVE: Choices = &[
    ("", "保留全部"),
    ("passed", "移除通过关键字"),
    ("wuks", "裁剪 WUKS 重试"),
    ("for", "裁剪 FOR 通过迭代"),
    ("while", "裁剪 WHILE 通过迭代"),
    ("all", "移除全部关键字"),
];
const FLATTEN: Choices = &[
    ("", "不扁平化"),
    ("for", "FOR 循环"),
    ("while", "WHILE 循环"),
    ("iteration", "循环迭代"),
];
struct ReportForm {
    parent: WeakEntity<Desk>,
    options: Options,
    follow: bool,
    log: Entity<InputState>,
    report: Entity<InputState>,
    colors: Entity<InputState>,
    level: Entity<InputState>,
    error: String,
}
impl ReportForm {
    fn new(
        prefs: &Preferences,
        parent: WeakEntity<Desk>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let o = &prefs.reports;
        let mut field = |v: String, hint: &'static str| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(v)
                    .placeholder(hint)
            })
        };
        Self {
            parent,
            options: o.clone(),
            follow: prefs.visible_follows_level,
            log: field(o.log_title.clone(), "使用默认日志标题"),
            report: field(o.report_title.clone(), "使用默认报告标题"),
            colors: field(o.report_background.clone(), "例如 green:red:yellow"),
            level: field(
                if o.suite_stat_level < 1 {
                    String::new()
                } else {
                    o.suite_stat_level.to_string()
                },
                "全部层级",
            ),
            error: String::new(),
        }
    }
    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let o = &mut self.options;
        o.log_title = self.log.read(cx).value().trim().into();
        o.report_title = self.report.read(cx).value().trim().into();
        o.report_background = self.colors.read(cx).value().trim().into();
        o.suite_stat_level = match self.level.read(cx).value().trim() {
            "" | "0" => -1,
            v => match v.parse::<i32>() {
                Ok(n @ 1..=99) => n,
                _ => {
                    self.error = "统计层级须为 0 到 99，留空显示全部层级。".into();
                    cx.notify();
                    return;
                }
            },
        };
        if self.follow {
            o.visible.clone_from(&o.level);
        }
        if o.validate().is_err() {
            self.error = "背景色请填写 通过:失败 或 通过:失败:跳过。".into();
            cx.notify();
            return;
        }
        let _ = self.parent.update(cx, |desk, cx| {
            desk.prefs.reports = o.clone();
            desk.prefs.visible_follows_level = self.follow;
            desk.save();
            cx.notify();
        });
        window.close_dialog(cx);
    }
    fn dropdown(
        &self,
        id: &'static str,
        choices: Choices,
        value: &str,
        change: fn(&mut Self, &str),
        cx: &Context<Self>,
    ) -> AnyElement {
        let current = choices
            .iter()
            .find(|(key, _)| *key == value)
            .copied()
            .unwrap_or(choices[0]);
        let form = cx.weak_entity();
        Button::new(id)
            .label(current.1)
            .dropdown_caret(true)
            .w_full()
            .justify_between()
            .dropdown_menu(move |mut menu, _, _| {
                for &(key, label) in choices {
                    let form = form.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(key == current.0)
                            .on_click(move |_, _, cx| {
                                let _ = form.update(cx, |form, cx| {
                                    change(form, key);
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            })
            .into_any_element()
    }
}
impl Render for ReportForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entry = |label: &'static str, input: AnyElement| {
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1p5()
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(label),
                )
                .child(input)
        };
        let o = &self.options;
        v_flex()
            .gap_4()
            .child(
                h_flex()
                    .gap_4()
                    .child(entry("日志标题", Input::new(&self.log).into_any_element()))
                    .child(entry(
                        "报告标题",
                        Input::new(&self.report).into_any_element(),
                    )),
            )
            .child(
                h_flex()
                    .gap_4()
                    .child(entry(
                        "消息阈值",
                        self.dropdown(
                            "level",
                            LEVELS,
                            &o.level,
                            |s, v| s.options.level = v.into(),
                            cx,
                        ),
                    ))
                    .child(entry(
                        "默认显示级别",
                        self.dropdown(
                            "visible",
                            VISIBLE,
                            if self.follow { "" } else { &o.visible },
                            |s, v| {
                                s.follow = v.is_empty();
                                s.options.visible = v.into()
                            },
                            cx,
                        ),
                    )),
            )
            .child(
                h_flex()
                    .gap_4()
                    .child(entry(
                        "关键字裁剪",
                        self.dropdown(
                            "remove",
                            REMOVE,
                            &o.remove_keywords,
                            |s, v| s.options.remove_keywords = v.into(),
                            cx,
                        ),
                    ))
                    .child(entry(
                        "循环扁平化",
                        self.dropdown(
                            "flatten",
                            FLATTEN,
                            &o.flatten_keywords,
                            |s, v| s.options.flatten_keywords = v.into(),
                            cx,
                        ),
                    )),
            )
            .child(
                h_flex()
                    .gap_4()
                    .child(entry(
                        "套件统计层级",
                        Input::new(&self.level).into_any_element(),
                    ))
                    .child(entry(
                        "报告背景色",
                        Input::new(&self.colors).into_any_element(),
                    )),
            )
            .child(
                Checkbox::new("split-log")
                    .label("拆分大体积日志")
                    .checked(o.split_log)
                    .on_change(cx.listener(|this, checked, _, cx| {
                        this.options.split_log = *checked;
                        cx.notify();
                    })),
            )
            .when(!self.error.is_empty(), |v| {
                v.child(
                    div()
                        .text_sm()
                        .text_color(palette::status("FAIL", cx))
                        .child(self.error.clone()),
                )
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .pt_2()
                    .child(dismiss().label("取消"))
                    .child(
                        Button::new("apply-settings")
                            .label("保存设置")
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| this.apply(window, cx))),
                    ),
            )
    }
}
