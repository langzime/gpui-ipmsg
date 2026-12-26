use super::ChatShell;
use crate::chat_shell::design as ds;
use gpui_kit::*;
use gpui_kit::component::{
    Disableable, Icon, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    input::Textarea,
};
use gpui_kit::assets::IconName;

impl ChatShell {
    pub(super) fn render_input_area(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let has_text = !self.compose_text.trim().is_empty();

        div()
            .v_flex()
            .flex_none()
            .w_full()
            .px_3()
            .pb_3()
            .pt(px(6.))
            .child(
                // Teams 风 composer：深色填充大圆角卡片 + 弱描边，无投影。
                div()
                    .v_flex()
                    .w_full()
                    .rounded(px(12.))
                    .bg(ds::COMPOSER_BG())
                    .border_1()
                    // 焦点进入编辑器时整卡描边变品牌橙，给出明确的输入焦点反馈。
                    .border_color(if self.compose_focused {
                        ds::FOCUS_BORDER()
                    } else {
                        ds::HAIRLINE()
                    })
                    .child(
                        Textarea::new(&self.compose_input)
                            .small()
                            .w_full()
                            .appearance(false)
                            .bordered(false)
                            // small 已把 editor 自身内边距收到 2/8；
                            // 这里只补 frame 外层间距，避免双重 padding 撑高输入框。
                            .px(px(6.))
                            .pt(px(5.))
                            .pb(px(2.)),
                    )
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px_2p5()
                            .pb(px(5.))
                            .pt(px(0.))
                            .child(
                                div()
                                    .h_flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .id("attach-file")
                                            .size(px(32.))
                                            .flex_none()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(8.))
                                            .text_color(ds::TEXT_MUTED())
                                            .cursor_pointer()
                                            .hover(|this| {
                                                this.bg(ds::ROW_HOVER())
                                                    .text_color(ds::TEXT_STRONG())
                                            })
                                            .on_click(cx.listener(
                                                |this, _, window, cx| {
                                                    this.send_files_for_selected(window, cx);
                                                },
                                            ))
                                            .child(
                                                Icon::new(IconName::Paperclip)
                                                    .size(px(17.)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("attach-folder")
                                            .size(px(32.))
                                            .flex_none()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(8.))
                                            .text_color(ds::TEXT_MUTED())
                                            .cursor_pointer()
                                            .hover(|this| {
                                                this.bg(ds::ROW_HOVER())
                                                    .text_color(ds::TEXT_STRONG())
                                            })
                                            .on_click(cx.listener(
                                                |this, _, window, cx| {
                                                    this.send_folder_for_selected(window, cx);
                                                },
                                            ))
                                            .child(
                                                Icon::new(IconName::FolderOpen)
                                                    .size(px(17.)),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .h_flex()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(ds::TEXT_FAINT())
                                            .child(t!("composer.hint").to_string()),
                                    )
                                    .child(
                                        Button::new("send")
                                            .small()
                                            .primary()
                                            .icon(IconName::SendHorizontal)
                                            .label(t!("chat.send").to_string())
                                            .disabled(!has_text)
                                            .on_click(cx.listener(
                                                move |this, _, window, cx| {
                                                    this.send_current_message(window, cx);
                                                },
                                            )),
                                    ),
                            ),
                    ),
            )
    }
}
