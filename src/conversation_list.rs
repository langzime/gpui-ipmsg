use super::ChatShell;
use crate::chat_shell::design as ds;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_kit::component::{
    Icon, Sizable, StyledExt,
    input::Input,
    scroll::ScrollableElement,
};
use gpui_kit::assets::IconName;

impl ChatShell {
    pub(super) fn render_conversation_list(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let search = self.search_text.trim().to_lowercase();
        let all_conversations = self.ui_state.read(cx).conversations().to_vec();
        let total = all_conversations.len();
        let selected_id = self.selected_id.clone();

        let mut visible: Vec<_> = all_conversations
            .iter()
            .filter(|conv| {
                if search.is_empty() {
                    return true;
                }
                let haystack = format!(
                    "{} {}",
                    conv.name.to_lowercase(),
                    conv.subtitle.to_lowercase()
                );
                haystack.contains(&search)
            })
            .collect();
        // 未读优先，其次保持 UiState 已排好的名称顺序（稳定排序）。
        visible.sort_by_key(|conv| std::cmp::Reverse(conv.unread));

        let searching = !search.is_empty();
        let show_initial_empty = !searching && total == 0;
        let show_no_results = searching && visible.is_empty();

        let mut list = div().v_flex().gap(px(1.)).px_2().pb_2().pt(px(2.));
        for conv in &visible {
            let is_selected = selected_id.as_ref() == Some(&conv.id);
            let (avatar_bg, avatar_fg) = ds::avatar_palette(&conv.name);
            let initial = ds::initial_of(&conv.name);
            let unread_badge = if conv.unread > 99 {
                "99+".to_string()
            } else {
                conv.unread.to_string()
            };
            let conv_id = conv.id.clone();

            list = list.child(
                div()
                    .id(format!("conv-{}", conv.id))
                    .w_full()
                    .rounded(ds::R_CHIP)
                    .cursor_pointer()
                    // Teams：选中行为稍亮的深灰圆角块（surface_raised），无左侧条。
                    .when(is_selected, |this| this.bg(ds::SURFACE_RAISED()))
                    .when(!is_selected, |this| {
                        this.hover(|this| this.bg(ds::ROW_HOVER()))
                    })
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap(px(10.))
                            .w_full()
                            .px_2p5()
                            .py(px(6.))
                            .child(
                                div()
                                    .size(px(36.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .bg(avatar_bg)
                                    .text_color(avatar_fg)
                                    .text_size(px(13.5))
                                    .font_semibold()
                                    .child(initial),
                            )
                            .child(
                                div()
                                    .v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .h_flex()
                                            .justify_between()
                                            .items_center()
                                            .gap_2()
                                            .w_full()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_size(px(13.5))
                                                    .font_semibold()
                                                    .text_color(ds::TEXT_STRONG())
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .whitespace_nowrap()
                                                    .child(conv.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .text_size(px(11.))
                                                    .text_color(if conv.unread > 0 {
                                                        ds::BRAND_HOVER()
                                                    } else {
                                                        ds::TEXT_FAINT()
                                                    })
                                                    .child(crate::app_state::list_time(
                                                        conv.last_ts,
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .h_flex()
                                            .justify_between()
                                            .items_center()
                                            .gap_2()
                                            .w_full()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_size(px(12.))
                                                    .text_color(ds::TEXT_MUTED())
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .whitespace_nowrap()
                                                    .child(conv.subtitle.clone()),
                                            )
                                            .when(conv.unread > 0, |this| {
                                                this.child(
                                                    div()
                                                        .flex_none()
                                                        .min_w(px(18.))
                                                        .h(px(18.))
                                                        .px(px(5.))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .rounded_full()
                                                        .bg(ds::BRAND())
                                                        .text_color(ds::ON_BRAND())
                                                        .text_size(px(10.))
                                                        .font_bold()
                                                        .child(unread_badge),
                                                )
                                            }),
                                    ),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_conversation(conv_id.clone(), cx);
                    })),
            );
        }

        div()
            .v_flex()
            .w_full()
            .h_full()
            .min_h_0()
            .bg(ds::PANEL_BG())
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .pt(px(12.))
                    .pb(px(6.))
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_bold()
                            .text_color(ds::TEXT_STRONG())
                            .child(t!("app.conversation").to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(ds::TEXT_FAINT())
                            .child(t!("chat.conversation_count", count = total).to_string()),
                    ),
            )
            .child(
                // Teams 风深色填充搜索框：surface 底 + 8px 圆角 + 弱描边。
                div()
                    .px_3()
                    .pb(px(8.))
                    .child(
                        div()
                            .h(px(32.))
                            .flex()
                            .items_center()
                            .rounded(px(8.))
                            .bg(ds::SURFACE())
                            .border_1()
                            .border_color(if self.search_focused {
                                ds::FOCUS_BORDER()
                            } else {
                                ds::HAIRLINE()
                            })
                            .px_3()
                            .child(
                                Input::new(&self.search_input)
                                    .appearance(false)
                                    .bordered(false)
                                    .small()
                                    .w_full()
                                    .prefix(
                                        Icon::new(IconName::Search)
                                            .size(px(15.))
                                            .text_color(ds::TEXT_FAINT()),
                                    ),
                            ),
                    ),
            )
            .when(show_initial_empty, |this| {
                this.child(
                    div()
                        .v_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .px_8()
                        .child(
                            div()
                                .size(px(64.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .bg(ds::BRAND_SOFT())
                                .child(
                                    Icon::new(IconName::MessagesSquare)
                                        .size(px(28.))
                                        .text_color(ds::BRAND_HOVER()),
                                ),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .text_color(ds::TEXT_MUTED())
                                .child(t!("chat.no_conversations").to_string()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_center()
                                .text_color(ds::TEXT_FAINT())
                                .child(t!("chat.empty_hint").to_string()),
                        ),
                )
            })
            .when(show_no_results, |this| {
                this.child(
                    div().flex_1().flex().items_center().justify_center().child(
                        div()
                            .text_xs()
                            .text_color(ds::TEXT_FAINT())
                            .child(t!("chat.no_results").to_string()),
                    ),
                )
            })
            .when(!show_initial_empty && !show_no_results, |this| {
                this.child(
                    div()
                        .id("conversation-list-scroll")
                        .v_flex()
                        .flex_1()
                        .min_h_0()
                        .track_scroll(&self.conversation_scroll_handle)
                        .overflow_y_scroll()
                        .vertical_scrollbar(&self.conversation_scroll_handle)
                        .child(list),
                )
            })
    }
}
