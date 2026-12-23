use super::{
    ssh::{Password, State, Target, directory},
    worker::{Command, Key, MAX_FILES},
};
use crate::{Desk, palette};
use gpui_kit::{
    component::{
        ActiveTheme, Icon, IconName, Sizable, WindowExt,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

#[derive(Clone)]
struct LoginForm {
    existing: Option<std::path::PathBuf>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    path: Entity<InputState>,
}

impl LoginForm {
    fn read(&self, cx: &App) -> anyhow::Result<(Target, Password)> {
        let field = |e: &Entity<InputState>| e.read(cx).value().trim().to_string();
        let raw = field(&self.path);
        let path = if raw.is_empty() {
            String::new()
        } else {
            let path = directory::normalize(&raw)
                .ok_or_else(|| anyhow::anyhow!("请输入远程绝对路径，或留空浏览主目录"))?;
            if !raw.ends_with('/') && path.to_ascii_lowercase().ends_with(".xml") {
                path
            } else {
                format!("{}/", path.trim_end_matches('/'))
            }
        };
        let target = Target {
            host: field(&self.host),
            port: field(&self.port).parse().unwrap_or(0),
            username: field(&self.user),
            path,
        };
        target.validate()?;
        // Spaces in a password are significant. No credential is a member of
        // the serializable watch plan or included in a diagnostic.
        let secret = Password::new(self.password.read(cx).value().to_string());
        anyhow::ensure!(
            !secret.is_empty() && !secret.contains('\0'),
            "请输入 SSH 密码"
        );
        Ok((target, secret))
    }
}

fn field(label: &'static str, id: &'static str, input: &Entity<InputState>, tab: isize) -> Div {
    v_flex()
        .min_w_0()
        .gap_1p5()
        .text_sm()
        .child(label)
        .child(Input::new(input).id(id).accessibility_id(id).tab_index(tab))
}

impl Desk {
    pub(super) fn ssh_dialog(
        &self,
        existing: Option<&Target>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut new = |placeholder: &'static str, value: &str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder(placeholder)
                    .default_value(value.to_owned())
            })
        };
        let form = LoginForm {
            existing: existing.map(Target::key),
            host: new("主机名或 IP 地址", existing.map_or("", |t| &t.host), cx),
            port: new("22", &existing.map_or(22, |t| t.port).to_string(), cx),
            user: new("SSH 用户名", existing.map_or("", |t| &t.username), cx),
            path: new(
                "留空浏览主目录，或输入目录、XML 文件的绝对路径",
                existing.map_or("", |t| &t.path),
                cx,
            ),
            password: cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder("仅用于本次连接和自动重连")
                    .masked(true)
            }),
        };
        let focus = if existing.is_some() {
            &form.password
        } else {
            &form.host
        };
        focus.focus_handle(cx).focus(w, cx);
        let owner = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, cx| {
            let owner = owner.clone();
            let input = form.clone();
            let endpoint = h_flex()
                .gap_3()
                .child(field("主机", "ssh-host", &form.host, 1).flex_1())
                .child(field("端口", "ssh-port", &form.port, 2).w(px(96.)));
            let credentials = h_flex()
                .gap_3()
                .child(field("用户名", "ssh-user", &form.user, 3).flex_1())
                .child(field("密码", "ssh-password", &form.password, 4).flex_1());
            let hint = "路径留空可浏览，填写后直接监听。首次连接需核对主机指纹。密码不保存。";
            let connect = Button::new("ssh-connect")
                .primary()
                .icon(IconName::SquareTerminal)
                .label("登录")
                .on_click(move |_, w, cx| {
                    let _ = owner.update(cx, |desk, cx| desk.login_ssh(&input, w, cx));
                });
            let cancel = Button::new("ssh-cancel")
                .label("取消")
                .on_click(|_, w, cx| w.close_dialog(cx));
            dialog
                .title("SSH 远程监听")
                .width(px(568.))
                .child(
                    v_flex()
                        .gap_3()
                        .child(endpoint)
                        .child(credentials)
                        .child(field("远程路径（可选）", "ssh-path", &form.path, 5))
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(hint),
                        ),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(cancel)
                        .child(connect),
                )
        });
    }

    fn login_ssh(&mut self, input: &LoginForm, w: &mut Window, cx: &mut Context<Self>) {
        let (target, password) = match input.read(cx) {
            Ok(pair) => pair,
            Err(e) => {
                w.push_notification(e.to_string(), cx);
                return;
            }
        };
        let path = target.key();
        let plan = &mut self.prefs.live;
        let reconnect =
            input.existing.as_ref() == Some(&path) && self.live.view.targets.contains_key(&path);
        if !reconnect
            && target.file()
            && plan.remote(&path).is_none()
            && plan.explicit_count() >= MAX_FILES
        {
            w.push_notification(
                format!("最多同时监听 {MAX_FILES} 个文件，请先移除其他监听"),
                cx,
            );
            return;
        }
        // Logging back in from an automatically discovered file must not
        // promote it to an independent subscription or undo exclusions.
        if !reconnect {
            plan.select_remote(target);
        } else if !target.directory()
            || !plan
                .selected
                .as_deref()
                .is_some_and(|selected| target.owns_key(selected))
        {
            plan.selected = Some(path.clone());
        }
        input.password.update(cx, |s, cx| s.set_value("", w, cx));
        w.close_dialog(cx);
        self.live.browser.open = false;
        self.set_live(true, w, cx);
        self.live.send(Command::Login(path, password));
    }

    fn forget_host(&self, key: Key, endpoint: String, w: &mut Window, cx: &mut Context<Self>) {
        let owner = cx.weak_entity();
        w.open_dialog(cx, move |dlg, _, _| {
            let endpoint = endpoint.clone();
            let owner = owner.clone();
            let key = key.clone();
            let warning = format!(
                "仅当已确认 {endpoint} 更换了密钥时才清除。下次登录需要重新输入密码并核对新指纹。"
            );
            let clear = Button::new("clear-pin")
                .label("清除旧指纹")
                .on_click(move |_, w, cx| {
                    w.close_dialog(cx);
                    let _ = owner.update(cx, |d, cx| {
                        d.prefs.live.pins.remove(&endpoint);
                        d.live.send(Command::Disconnect(key.clone()));
                        d.sync_live(w, cx);
                    });
                });
            dlg.title("清除已保存的主机指纹？").child(warning).footer(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("keep-pin")
                            .label("取消")
                            .on_click(|_, w, cx| w.close_dialog(cx)),
                    )
                    .child(clear),
            )
        });
    }

    fn trust_host(
        &mut self,
        key: &Key,
        authority: &str,
        hash: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.live.view.key.as_ref() != Some(key)
            || !matches!(self.live.view.connections.get(&key.path),Some(State::Verify(value)) if value==hash)
            || self
                .prefs
                .live
                .pins
                .get(authority)
                .is_some_and(|v| v != hash)
        {
            return;
        }
        self.prefs
            .live
            .pins
            .insert(authority.to_owned(), hash.to_owned());
        self.sync_live(w, cx);
        self.live.send(Command::Trust(key.clone(), hash.to_owned()));
    }

    pub(super) fn ssh_status(
        &self,
        target: &Target,
        key: &Key,
        state: &State,
        cx: &Context<Self>,
    ) -> Div {
        let authority = target.authority();
        let existing = self.prefs.live.pins.get(&authority);
        let conflict = matches!(state, State::Changed(_))
            || matches!(state,State::Verify(hash) if existing.is_some_and(|pin|pin!=hash));
        let cached = self.live.summary().is_some_and(|s| s.nodes > 0);
        let message = match state {
            State::Offline if cached => "已断开 · 当前显示本机缓存".into(),
            State::Waiting if cached => "远程文件已移走 · 显示上次缓存，等待新文件".into(),
            State::Offline => "未登录 · 请输入密码连接".into(),
            State::Connecting => "正在连接并验证主机…".into(),
            State::Verify(_) if !conflict => "首次连接 · 请与服务器管理员核对主机指纹".into(),
            State::Verify(_) | State::Changed(_) => {
                "主机指纹已变化，已阻止登录。请独立核实后再更新信任。".into()
            }
            State::Waiting => "已连接 · 等待远程文件创建".into(),
            State::Online if target.path.is_empty() => {
                "SFTP 已连接 · 选择要监听的文件或目录".into()
            }
            State::Online if target.directory() => "SFTP 已连接 · 递归监听目录".into(),
            State::Online => "SFTP 已连接 · 只读监听".into(),
            State::Retrying(seconds) => format!("连接中断 · {seconds} 秒后重连，保留已读日志"),
            State::Failed(text) | State::Unreadable(text) => text.clone(),
        };
        let color = if conflict || matches!(state, State::Failed(_) | State::Unreadable(_)) {
            palette::status("FAIL", cx)
        } else if matches!(state, State::Waiting | State::Online) {
            palette::status("PASS", cx)
        } else {
            palette::accent(cx)
        };
        let mut bar = h_flex()
            .gap_2()
            .child(
                Icon::new(IconName::SquareTerminal)
                    .small()
                    .text_color(color),
            )
            .child(div().flex_1().text_sm().text_color(color).child(message));
        let id = key.clone();
        if conflict {
            bar = bar.child(
                Button::new("ssh-forget")
                    .small()
                    .label("清除旧指纹…")
                    .on_click(cx.listener(move |d, _, w, cx| {
                        d.forget_host(id.clone(), authority.clone(), w, cx)
                    })),
            );
        } else if let State::Verify(hash) = state {
            let hash = hash.clone();
            let stop = id.clone();
            let cancel = Button::new("ssh-reject").small().label("取消").on_click(
                cx.listener(move |d, _, _, _| d.live.send(Command::Disconnect(stop.clone()))),
            );
            let accept = Button::new("ssh-trust")
                .small()
                .primary()
                .label("信任并连接")
                .on_click(
                    cx.listener(move |d, _, w, cx| d.trust_host(&id, &authority, &hash, w, cx)),
                );
            bar = bar.child(cancel).child(accept);
        } else if matches!(state, State::Offline | State::Failed(_)) {
            let target = target.clone();
            bar = bar.child(
                Button::new("ssh-login")
                    .small()
                    .primary()
                    .label("重新登录")
                    .on_click(cx.listener(move |d, _, w, cx| d.ssh_dialog(Some(&target), w, cx))),
            );
        } else {
            if !target.path.is_empty() && state.connected() {
                let dir = if target.directory() {
                    target.path.clone()
                } else {
                    directory::parent(&target.path)
                };
                let close = self.live.browser.open;
                bar = bar.child(
                    Button::new("ssh-browse")
                        .small()
                        .icon(IconName::FolderOpen)
                        .label(if close {
                            "返回监听"
                        } else {
                            "浏览目录"
                        })
                        .on_click(cx.listener(move |d, _, _, cx| {
                            if close {
                                d.live.browser.open = false;
                                cx.notify();
                            } else {
                                d.browse_remote(dir.clone(), cx);
                            }
                        })),
                );
            }
            bar = bar.child(
                Button::new("ssh-stop")
                    .small()
                    .label("断开连接")
                    .tooltip("断开此账号下所有共用连接的监听")
                    .on_click(
                        cx.listener(move |d, _, _, _| d.live.send(Command::Disconnect(id.clone()))),
                    ),
            );
        }
        v_flex()
            .flex_shrink_0()
            .px_4()
            .pb_2()
            .gap_1()
            .child(bar)
            .when(conflict, |v| {
                v.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("原指纹  {}", existing.map_or("—", String::as_str))),
                )
            })
            .when_some(
                match state {
                    State::Verify(hash) | State::Changed(hash) => Some(hash),
                    _ => None,
                },
                |v, hash| {
                    v.child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("主机指纹  {hash}")),
                    )
                },
            )
    }
}
