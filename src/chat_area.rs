use super::ChatShell;
use crate::chat_shell::design as ds;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Icon, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    label::Label,
    scroll::ScrollableElement,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

impl ChatShell {
    pub(super) fn render_chat_area(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let has_selection = self.selected_id.is_some();
        let (current_name, peer_addr, messages) = {
            let ui = self.ui_state.read(cx);
            let conv = self.selected_id.as_ref().and_then(|id| ui.conversation(id));
            let name = conv
                .map(|c| c.name.clone())
                .unwrap_or_else(|| t!("app.conversation").to_string());
            let addr = self.selected_id.clone().unwrap_or_default();
            let messages = conv
                .map(|c| ui.messages_for(&c.id).to_vec())
                .unwrap_or_default();
            (name, addr, messages)
        };
        let (peer_avatar_bg, peer_avatar_fg) = ds::avatar_palette(&current_name);
        let peer_initial = ds::initial_of(&current_name);
        let own_name = crate::logic::get_config().user.username;
        let (own_avatar_bg, own_avatar_fg) = ds::avatar_palette(&own_name);
        let own_initial = ds::initial_of(&own_name);
        // 对端未设置昵称时标题已是完整 IP:端口，副标题不再重复同一串地址，
        // 改为展示在线状态；有自定义昵称时副标题保留地址信息。
        let peer_subtitle = if peer_addr == current_name {
            t!("chat.online").to_string()
        } else {
            peer_addr.clone()
        };

        // 未选择任何会话：整页空态。
        if !has_selection {
            return div()
                .v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_4()
                .bg(ds::CHAT_BG())
                .child(
                    div()
                        .size(px(84.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(24.))
                        .bg(ds::BRAND_SOFT())
                        .child(
                            Icon::new(IconName::MessagesSquare)
                                .size(px(38.))
                                .text_color(ds::BRAND_HOVER()),
                        ),
                )
                .child(
                    div()
                        .text_lg()
                        .font_bold()
                        .text_color(ds::TEXT_STRONG())
                        .child(t!("chat.empty_title").to_string()),
                )
                .child(
                    div()
                        .max_w(px(320.))
                        .text_sm()
                        .text_center()
                        .text_color(ds::TEXT_MUTED())
                        .child(t!("chat.empty_hint").to_string()),
                );
        }

        // 每行是滚动容器的直接子元素（稳定 id = message.id），`scroll_to_item`
        // 才能按行索引定位，供上翻 prepend 后恢复视口位置。
        // 紧凑布局参考 rusty-teams message_row：头像 28、组间距 8/2、气泡
        // 内边距 12/7、时间与回执合并为一行；同一发送方的连续消息成组，
        // 续行用占位头像对齐，气泡小尾巴只保留在每组最后一条。
        let mut rows: Vec<AnyElement> = Vec::with_capacity(messages.len());
        let last_idx = messages.len().saturating_sub(1);
        for (idx, message) in messages.iter().enumerate() {
            let series_start = idx == 0 || messages[idx - 1].is_me != message.is_me;
            let series_end = idx == last_idx || messages[idx + 1].is_me != message.is_me;
            let message = message.clone();
            // 会话对端地址：气泡操作（接收/取消/重试）都以对端为目标。
            let peer = if message.is_me {
                message.to
            } else {
                message.from
            };
            let is_me = message.is_me;

            // 真实时间戳：旧记录 ts=0 时为空串，各 meta 行据此隐藏时间，
            // 不再对历史消息显示伪造的“现在”。
            let time_label = crate::app_state::bubble_time(message.ts);
            // 日期分隔标签只在跨越本机自然日时出现。分隔元素放在本消息
            // wrapper 内部（而非额外占一行 rows），保持 rows 与消息严格
            // 一一对应，上翻 prepend 后的 scroll_to_item(anchor + count)
            // 行索引锚点不受影响。
            let show_date_separator = message.ts > 0
                && (idx == 0
                    || messages[idx - 1].ts == 0
                    || crate::app_state::is_newer_day(messages[idx - 1].ts, message.ts));
            let date_label = if show_date_separator {
                crate::app_state::date_separator(message.ts)
            } else {
                String::new()
            };

            // 历史中存在既无文本也无文件的空记录（空包/文件组分隔记录），
            // 不渲染只含时间的空气泡；保留同 id 的零高行以维持按行滚动索引对齐。
            if message.text.is_empty() && message.file.is_none() && !message.failed {
                rows.push(
                    div()
                        .id(format!("msg-{}", message.id))
                        .w_full()
                        .h(px(0.))
                        .into_any_element(),
                );
                continue;
            }

            // 短单行文本：时间/回执内联到文字右侧底部（Telegram/Teams 紧凑式），
            // 长文本与多行文本仍在气泡底部独占一行 meta。
            let is_inline_text = message.file.is_none()
                && !message.failed
                && !message.text.is_empty()
                && !message.text.contains('\n')
                && message.text.chars().count() <= 20;

            // ---- 气泡主体：Rusty Teams 深色卡片（紧凑规格）----
            // 自己：暖棕 bubble_own；对方：深灰 bubble_other + 细描边。
            let mut bubble = div()
                .v_flex()
                .max_w(px(480.))
                .px_3()
                .py(px(6.))
                .rounded(ds::R_BUBBLE)
                .when(is_me, |this| {
                    this.bg(ds::BUBBLE_OWN())
                        .when(series_end, |b| b.rounded_br(px(4.)))
                })
                .when(!is_me, |this| {
                    this.bg(ds::BUBBLE_OTHER())
                        .border_1()
                        .border_color(ds::HAIRLINE())
                        .when(series_end, |b| b.rounded_bl(px(4.)))
                });

            if let Some(transfer) = &message.file {
                // 文件 / 文件夹卡片（rusty-teams file_view：34 图标 + 两行文案，
                // “在文件夹中打开”收为卡片右侧的小图标按钮，不再独占一行）。
                let icon = if transfer.is_dir {
                    IconName::FolderOpen
                } else {
                    IconName::FileText
                };
                let transfer_active = !transfer.saved && !transfer.error && !transfer.canceled;
                let openable =
                    !transfer_active && transfer.local_path.is_some() && (is_me || transfer.saved);
                let mut file_card = div()
                    .h_flex()
                    .items_center()
                    .gap_2p5()
                    .w_full()
                    .min_w(px(224.))
                    .max_w(px(340.))
                    .p_2()
                    .rounded(ds::R_CHIP)
                    .when(is_me, |this| {
                        // 暖橙气泡上的内嵌卡片：随主题的半透明叠层。
                        this.bg(ds::BUBBLE_OVERLAY())
                            .border_1()
                            .border_color(ds::BUBBLE_OVERLAY_BORDER())
                    })
                    .when(!is_me, |this| {
                        this.bg(ds::APP_BG())
                            .border_1()
                            .border_color(ds::HAIRLINE())
                    })
                    .child(
                        div()
                            .size(px(34.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .when(is_me, |this| this.bg(ds::BUBBLE_ICON_BG()))
                            .when(!is_me, |this| this.bg(ds::BRAND_SOFT()))
                            .child(
                                Icon::new(icon)
                                    .size(px(17.))
                                    .when(is_me, |i| i.text_color(ds::OWN_READ()))
                                    .when(!is_me, |i| i.text_color(ds::BRAND_HOVER())),
                            ),
                    )
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_semibold()
                                    .text_color(ds::TEXT_STRONG())
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .child(transfer.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(if is_me {
                                        ds::OWN_META()
                                    } else {
                                        ds::TEXT_FAINT()
                                    })
                                    .child(if transfer.is_dir {
                                        t!("transfer.folder_kind").to_string()
                                    } else {
                                        format_size(transfer.size)
                                    }),
                            ),
                    );
                if openable {
                    let transfer = transfer.clone();
                    file_card = file_card.child(
                        Button::new(format!(
                            "open-folder-{}-{}",
                            transfer.packet_no, transfer.file_id
                        ))
                        .xsmall()
                        .ghost()
                        .icon(IconName::FolderOpen)
                        .tooltip(t!("chat.open_in_folder").to_string())
                        .on_click(cx.listener(move |this, _, _, _cx| {
                            this.open_transfer_in_folder(transfer.clone());
                        })),
                    );
                }
                bubble = bubble.child(file_card);
            } else if !message.text.is_empty() {
                let text_color = if is_me { ds::TEXT_STRONG() } else { ds::TEXT() };
                if is_inline_text {
                    // 短消息：正文与时间/回执同一行，时间贴右下，气泡只有一行高。
                    let show_time = !time_label.is_empty();
                    let show_receipt = is_me && message.delivered;
                    bubble = bubble.child(
                        div()
                            .h_flex()
                            .items_end()
                            .gap(px(9.))
                            .child(
                                div()
                                    .min_w_0()
                                    .child(
                                        // selectable：注册进窗口 TextSelection，
                                        // 支持鼠标拖选 + Ctrl/Cmd+C（焦点在输入框
                                        // 且其无选区时 Copy 会 propagate 到 Root）。
                                        Label::new(message.text.clone())
                                            .id(format!("msg-text-{}", message.id))
                                            .selectable(true)
                                            .text_size(px(13.5))
                                            .line_height(px(19.))
                                            .text_color(text_color),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .h_flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .pb(px(1.))
                                    .when(show_time, |this| {
                                        this.child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(if is_me {
                                                    ds::OWN_META()
                                                } else {
                                                    ds::TEXT_FAINT()
                                                })
                                                .child(time_label.clone()),
                                        )
                                    })
                                    .when(show_receipt, |this| {
                                        this.child(
                                            Icon::new(IconName::CheckCheck)
                                                .size(px(12.))
                                                .text_color(ds::OWN_READ()),
                                        )
                                    }),
                            ),
                    );
                } else {
                    bubble = bubble.child(
                        Label::new(message.text.clone())
                            .id(format!("msg-text-{}", message.id))
                            .selectable(true)
                            .text_size(px(13.5))
                            .line_height(px(19.))
                            .text_color(text_color),
                    );
                }
            }

            // ---- 底部元信息：时间 / 送达回执合并为一行；失败时合并重试 ----
            if message.failed {
                let message_for_click = message.clone();
                bubble = bubble.child(
                    div()
                        .mt(px(4.))
                        .w_full()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(if is_me {
                                    ds::OWN_META()
                                } else {
                                    ds::TEXT_FAINT()
                                })
                                .child(time_label.clone()),
                        )
                        .child(div().flex_1())
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(if is_me {
                                    ds::DANGER_LIGHT()
                                } else {
                                    ds::DANGER()
                                })
                                .child(t!("transfer.send_failed").to_string()),
                        )
                        .child(
                            Button::new(format!("retry-{}", message.id))
                                .xsmall()
                                .primary()
                                .icon(IconName::RotateCcw)
                                .label(t!("chat.retry").to_string())
                                .on_click(cx.listener(move |this, _, _, _cx| {
                                    this.retry_message(message_for_click.clone());
                                })),
                        ),
                );
            } else if message.file.is_none() && !is_inline_text {
                // 长文本消息：时间/回执在正文下方独占一行；
                // 短文本已内联到正文行尾；文件消息的时间/回执并入传输状态行。
                let show_time = !time_label.is_empty();
                let show_receipt = is_me && message.delivered;
                if show_time || show_receipt {
                    bubble = bubble.child(
                        div()
                            .mt(px(3.))
                            .h_flex()
                            .items_center()
                            .gap_1p5()
                            .when(is_me, |this| this.justify_end())
                            .when(!is_me, |this| this.justify_start())
                            .when(show_time, |this| {
                                this.child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(if is_me {
                                            ds::OWN_META()
                                        } else {
                                            ds::TEXT_FAINT()
                                        })
                                        .child(time_label.clone()),
                                )
                            })
                            .when(show_receipt, |this| {
                                this.child(
                                    div()
                                        .h_flex()
                                        .items_center()
                                        .gap(px(3.))
                                        .child(
                                            Icon::new(IconName::CheckCheck)
                                                .size(px(12.))
                                                .text_color(ds::OWN_READ()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(ds::OWN_READ())
                                                .child(t!("transfer.delivered").to_string()),
                                        ),
                                )
                            }),
                    );
                }
            }

            if !message.failed
                && let Some(transfer) = &message.file
            {
                let is_receiving = !transfer.saved
                    && !transfer.error
                    && !transfer.canceled
                    && (transfer.received > 0 || transfer.current_file.is_some());
                let status = if is_me {
                    if transfer.canceled {
                        t!("transfer.canceled").to_string()
                    } else if transfer.error {
                        t!("transfer.send_failed").to_string()
                    } else if transfer.saved {
                        t!("transfer.sent").to_string()
                    } else if transfer.sending {
                        t!("transfer.sending").to_string()
                    } else {
                        t!("transfer.waiting_peer").to_string()
                    }
                } else if transfer.canceled {
                    t!("transfer.canceled").to_string()
                } else if transfer.error {
                    t!("transfer.download_failed").to_string()
                } else if transfer.saved {
                    t!("transfer.saved").to_string()
                } else if is_receiving {
                    if transfer.is_dir {
                        t!("transfer.receiving").to_string()
                    } else if transfer.size > 0 {
                        let percent = ((transfer.received as f64 / transfer.size as f64) * 100.0)
                            .clamp(0.0, 100.0);
                        t!(
                            "transfer.receiving_progress",
                            received = transfer.received,
                            total = transfer.size,
                            percent = format!("{:.0}", percent)
                        )
                        .to_string()
                    } else {
                        t!("transfer.receiving_bytes", received = transfer.received).to_string()
                    }
                } else {
                    t!("transfer.waiting_receive").to_string()
                };

                // 状态文案 + 取消/接收操作合并为同一紧凑行；“打开文件夹”
                // 已收进文件卡片右侧的图标按钮，不再独占一行。
                let mut footer = div()
                    .mt(px(3.))
                    .w_full()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.))
                            .text_color(if is_me {
                                ds::OWN_META()
                            } else {
                                ds::TEXT_MUTED()
                            })
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(status),
                    );

                if !is_me && !transfer.saved && !transfer.error && !transfer.canceled {
                    let transfer = transfer.clone();
                    footer = footer.child(
                        Button::new(format!(
                            "cancel-{}-{}",
                            transfer.packet_no, transfer.file_id
                        ))
                        .xsmall()
                        .ghost()
                        .label(t!("chat.cancel_receive").to_string())
                        .on_click(cx.listener(move |this, _, _, _cx| {
                            this.cancel_transfer(peer, transfer.clone(), false);
                        })),
                    );
                } else if is_me && !transfer.saved && !transfer.error && !transfer.canceled {
                    let transfer = transfer.clone();
                    footer = footer.child(
                        Button::new(format!(
                            "cancel-send-{}-{}",
                            transfer.packet_no, transfer.file_id
                        ))
                        .xsmall()
                        .ghost()
                        .label(t!("chat.cancel_send").to_string())
                        .on_click(cx.listener(move |this, _, _, _cx| {
                            this.cancel_transfer(peer, transfer.clone(), true);
                        })),
                    );
                }

                // 待接收（传输尚未开始）：接收主按钮与状态同一行。
                if !is_me && !transfer.saved && !transfer.canceled && !is_receiving {
                    let transfer = transfer.clone();
                    footer = footer.child(
                        Button::new(format!("recv-{}-{}", transfer.packet_no, transfer.file_id))
                            .xsmall()
                            .primary()
                            .icon(IconName::Download)
                            .label(t!("chat.receive").to_string())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.receive_attachment(peer, transfer.clone(), window, cx);
                            })),
                    );
                }

                // 时间 / 已送达回执并入状态行末尾：文件卡片下方只保留一行。
                let show_file_time = !time_label.is_empty();
                let show_file_receipt = is_me && message.delivered;
                if show_file_time || show_file_receipt {
                    footer = footer.child(
                        div()
                            .flex_none()
                            .h_flex()
                            .items_center()
                            .gap_1p5()
                            .when(show_file_time, |this| {
                                this.child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(if is_me {
                                            ds::OWN_META()
                                        } else {
                                            ds::TEXT_FAINT()
                                        })
                                        .child(time_label.clone()),
                                )
                            })
                            .when(show_file_receipt, |this| {
                                this.child(
                                    div()
                                        .h_flex()
                                        .items_center()
                                        .gap(px(3.))
                                        .child(
                                            Icon::new(IconName::CheckCheck)
                                                .size(px(12.))
                                                .text_color(ds::OWN_READ()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(ds::OWN_READ())
                                                .child(t!("transfer.delivered").to_string()),
                                        ),
                                )
                            }),
                    );
                }

                bubble = bubble.child(footer);

                // 接收中：贴底 3px 细进度条（百分比已包含在状态文案里）；
                // 文件夹接收时另起一行显示当前文件名。
                if !is_me && !transfer.saved && !transfer.canceled && is_receiving {
                    if transfer.is_dir {
                        bubble = bubble.child(
                            div()
                                .mt(px(3.))
                                .text_size(px(10.5))
                                .text_color(ds::TEXT_MUTED())
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(
                                    transfer
                                        .current_file
                                        .clone()
                                        .map(|name| {
                                            t!("transfer.receiving_file", name = name).to_string()
                                        })
                                        .unwrap_or_else(|| {
                                            t!("transfer.receiving_folder").to_string()
                                        }),
                                ),
                        );
                    } else {
                        let bar_width = 240.0_f32;
                        let total = transfer.size.max(1) as f32;
                        let ratio = (transfer.received as f32 / total).clamp(0.0, 1.0);
                        bubble = bubble.child(
                            div()
                                .mt(px(5.))
                                .w(px(bar_width))
                                .h(px(3.))
                                .rounded_full()
                                .bg(ds::HAIRLINE())
                                .child(
                                    div()
                                        .h_full()
                                        .rounded_full()
                                        .bg(ds::BRAND_HOVER())
                                        .w(px(bar_width * ratio)),
                                ),
                        );
                    }
                }
            }

            let avatar = if is_me {
                div()
                    .size(px(28.))
                    .mt(px(2.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(own_avatar_bg)
                    .text_color(own_avatar_fg)
                    .text_size(px(11.))
                    .font_semibold()
                    .child(own_initial.clone())
            } else {
                div()
                    .size(px(28.))
                    .mt(px(2.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(peer_avatar_bg)
                    .text_color(peer_avatar_fg)
                    .text_size(px(11.))
                    .font_semibold()
                    .child(peer_initial.clone())
            };

            // 连续消息的续行：用同尺寸空位占位，气泡与组首行保持对齐。
            let lead: AnyElement = if series_start {
                avatar.into_any_element()
            } else {
                div()
                    .size(px(28.))
                    .mt(px(2.))
                    .flex_none()
                    .into_any_element()
            };

            let body = div().max_w(px(520.)).min_w_0().child(bubble);
            let row = if is_me {
                div()
                    .h_flex()
                    .items_start()
                    .justify_end()
                    .gap_2()
                    .w_full()
                    .child(body)
                    .child(lead)
            } else {
                div()
                    .h_flex()
                    .items_start()
                    .justify_start()
                    .gap_2()
                    .w_full()
                    .child(lead)
                    .child(body)
            };

            // 日期分隔胶囊（今天/昨天/日期）位于消息行上方、同一 wrapper 内，
            // 不额外占用 rows 索引项，保证滚动锚点的行索引与消息一一对应。
            let mut wrapper = div()
                .id(format!("msg-{}", message.id))
                .w_full()
                .flex()
                .flex_col()
                // 滚动元素自身的顶部 padding 在 GPUI 滚动合成下首屏不可靠
                // （内容会贴到滚动视口顶），垂直节奏统一由 wrapper 承担：
                // 无分隔标签的首行给 10px 顶部留白，其余沿用组首 5px、续行 1px；
                // 末行给 10px 底部留白。有分隔标签时顶部由标签容器的 pt 控制。
                .pt(if show_date_separator {
                    px(0.)
                } else if idx == 0 {
                    px(10.)
                } else if series_start {
                    px(5.)
                } else {
                    px(1.)
                })
                .pb(if idx == last_idx { px(10.) } else { px(0.) });
            if show_date_separator {
                wrapper = wrapper.child(
                    div()
                        .w_full()
                        .flex()
                        .justify_center()
                        .pt(px(10.))
                        .pb(px(4.))
                        .child(
                            div()
                                .px(px(10.))
                                .py(px(2.))
                                .rounded_full()
                                .bg(ds::SURFACE_RAISED())
                                .text_size(px(11.))
                                .text_color(ds::TEXT_FAINT())
                                .child(date_label),
                        ),
                );
            }
            rows.push(wrapper.child(row).into_any_element());
        }

        div()
            .v_flex()
            .size_full()
            .min_h_0()
            .bg(ds::CHAT_BG())
            // 顶部会话信息条（Rusty Teams：与消息区同底，仅底部 1px 分割）
            .child(
                div()
                    .h_flex()
                    .flex_none()
                    .h(px(52.))
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .px_4()
                    .bg(ds::CHAT_BG())
                    .border_b_1()
                    .border_color(ds::HAIRLINE())
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap(px(10.))
                            .min_w_0()
                            .child(
                                div()
                                    .size(px(34.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .bg(peer_avatar_bg)
                                    .text_color(peer_avatar_fg)
                                    .text_size(px(14.))
                                    .font_semibold()
                                    .child(peer_initial),
                            )
                            .child(
                                div()
                                    .v_flex()
                                    .min_w_0()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(14.5))
                                            .font_bold()
                                            .text_color(ds::TEXT_STRONG())
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .whitespace_nowrap()
                                            .child(current_name),
                                    )
                                    .child(
                                        div()
                                            .h_flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                div().size(px(7.)).rounded_full().bg(ds::SUCCESS()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.))
                                                    .text_color(ds::TEXT_MUTED())
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .whitespace_nowrap()
                                                    .child(peer_subtitle),
                                            ),
                                    ),
                            ),
                    ),
            )
            // 消息滚动区
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .when(messages.is_empty(), |this| {
                        this.items_center().justify_center().child(
                            div()
                                .v_flex()
                                .items_center()
                                .gap_3()
                                .px_8()
                                .child(
                                    Icon::new(IconName::MessageSquare)
                                        .size(px(30.))
                                        .text_color(ds::TEXT_FAINT()),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(ds::TEXT_MUTED())
                                        .child(t!("chat.no_messages").to_string()),
                                ),
                        )
                    })
                    .when(!messages.is_empty(), |this| {
                        this.child(
                            div()
                                .id("message-scroll")
                                .v_flex()
                                .size_full()
                                // 水平内边距留在滚动元素上（横向不滚动，padding
                                // 正常生效）；纵向留白由首/末 wrapper 与日期标签
                                // 容器承担——滚动元素自身的纵向 padding 在首屏
                                // 短内容场景会被滚动合成吞掉，与会话列表的写法对齐。
                                .px(px(14.))
                                .track_scroll(&self.message_scroll_handle)
                                .overflow_y_scroll()
                                .vertical_scrollbar(&self.message_scroll_handle)
                                .children(rows),
                        )
                    }),
            )
            // 输入区
            .child(self.render_input_area(window, cx))
    }

    /// 文件拖入窗口时的全屏遮罩：提示松开即发送到当前选中会话，并展示
    /// 顶层文件 / 文件夹计数。遮罩自身不放任何交互控件，根元素的 drop
    /// 监听按根 hitbox 命中，因此不会拦截放置事件。
    pub(super) fn render_file_drop_overlay(
        &self,
        cx: &mut Context<ChatShell>,
    ) -> impl IntoElement + use<> {
        let target_name = self
            .selected_id
            .as_ref()
            .and_then(|id| self.ui_state.read(cx).conversation(id))
            .map(|conv| conv.name.clone());
        let has_target = target_name.is_some();
        let file_count = self.file_drag_files;
        let dir_count = self.file_drag_dirs;

        let mut chips = div()
            .h_flex()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap_2();
        if file_count > 0 {
            chips = chips.child(drop_count_chip(
                IconName::FileUp,
                t!("drop.files", count = file_count).to_string(),
            ));
        }
        if dir_count > 0 {
            chips = chips.child(drop_count_chip(
                IconName::FolderUp,
                t!("drop.folders", count = dir_count).to_string(),
            ));
        }

        let hint = if has_target {
            t!("drop.hint").to_string()
        } else {
            t!("drop.no_conversation").to_string()
        };

        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            // 与关闭确认遮罩一致的黑色半透明 scrim。
            .bg(ds::hexa(0x000000, 0.45))
            .child(
                div()
                    .v_flex()
                    .items_center()
                    .gap_3()
                    .w(px(420.))
                    .px(px(32.))
                    .py(px(28.))
                    .rounded(px(18.))
                    .bg(ds::CARD_BG())
                    .border_1()
                    .border_color(if has_target {
                        ds::BRAND()
                    } else {
                        ds::HAIRLINE()
                    })
                    .shadow_sm()
                    .child(
                        div()
                            .size(px(64.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(ds::BRAND_SOFT())
                            .child(
                                Icon::new(IconName::Upload)
                                    .size(px(30.))
                                    .text_color(ds::BRAND()),
                            ),
                    )
                    .child(
                        div()
                            .text_xl()
                            .font_bold()
                            .text_color(ds::TEXT_STRONG())
                            .child(t!("drop.title").to_string()),
                    )
                    .when_some(target_name, |this, name| {
                        this.child(
                            div()
                                .text_sm()
                                .font_medium()
                                .text_color(ds::BRAND_HOVER())
                                .child(t!("drop.target", name = name).to_string()),
                        )
                    })
                    .child(chips)
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_center()
                            .text_color(ds::TEXT_MUTED())
                            .child(hint),
                    ),
            )
    }
}

/// 拖放遮罩中的文件 / 文件夹计数胶囊。
fn drop_count_chip(icon: IconName, label: String) -> AnyElement {
    div()
        .h_flex()
        .items_center()
        .gap_1p5()
        .px_3()
        .py(px(6.))
        .rounded_full()
        .bg(ds::BRAND_SOFT())
        .text_size(px(12.5))
        .font_semibold()
        .text_color(ds::BRAND_HOVER())
        .child(Icon::new(icon).size(px(14.)))
        .child(label)
        .into_any_element()
}

/// 人类可读的文件大小（协议中 size 为字节数）。
fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if bytes == 0 {
        "—".to_string()
    } else if b < KB {
        format!("{} B", bytes)
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}
