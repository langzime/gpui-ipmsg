use std::sync::Arc;

use super::ChatShell;
use crate::app_state;
use crate::chat_shell::design as ds;
use crate::config::{CloseBehavior, LanguageEncoding, ThemeMode, UiLanguage};
use crate::logic;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_kit::component::{
    Icon, Root, Sizable, StyledExt, TitleBar,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    scroll::Scrollbar,
};
use gpui_kit::assets::IconName;

/// Settings 窗口句柄：以 GPUI Global 收拢，替代原先的静态 `Mutex`（中期项 1）。
#[derive(Default)]
struct SettingsWindowHandle(Option<AnyWindowHandle>);
impl Global for SettingsWindowHandle {}

/// 设置窗口左侧分类（主从布局的“主”）。
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum SettingsSection {
    #[default]
    Profile,
    General,
    Appearance,
    Language,
}

impl SettingsSection {
    fn all() -> [SettingsSection; 4] {
        [
            SettingsSection::Profile,
            SettingsSection::General,
            SettingsSection::Appearance,
            SettingsSection::Language,
        ]
    }

    /// 分类在右侧滚动页中的顺序索引，必须与渲染的直接子元素顺序一致，
    /// 供 `ScrollHandle::top_item` / `scroll_to_top_of_item` 定位。
    fn index(self) -> usize {
        match self {
            SettingsSection::Profile => 0,
            SettingsSection::General => 1,
            SettingsSection::Appearance => 2,
            SettingsSection::Language => 3,
        }
    }

    fn nav_id(self) -> &'static str {
        match self {
            SettingsSection::Profile => "settings-nav-profile",
            SettingsSection::General => "settings-nav-general",
            SettingsSection::Appearance => "settings-nav-appearance",
            SettingsSection::Language => "settings-nav-language",
        }
    }

    fn icon(self) -> IconName {
        match self {
            SettingsSection::Profile => IconName::User,
            SettingsSection::General => IconName::SlidersHorizontal,
            SettingsSection::Appearance => IconName::Palette,
            SettingsSection::Language => IconName::Languages,
        }
    }

    fn title(self) -> String {
        match self {
            SettingsSection::Profile => t!("settings.section_profile").to_string(),
            SettingsSection::General => t!("settings.section_general").to_string(),
            SettingsSection::Appearance => t!("settings.section_appearance").to_string(),
            SettingsSection::Language => t!("settings.section_language").to_string(),
        }
    }

    /// 左栏窄菜单使用的短名称（右栏页标题仍用完整 [`title`]）。
    fn nav_title(self) -> String {
        match self {
            SettingsSection::Profile => t!("settings.section_profile").to_string(),
            SettingsSection::General => t!("settings.section_general").to_string(),
            SettingsSection::Appearance => t!("settings.section_appearance").to_string(),
            SettingsSection::Language => t!("settings.section_language_nav").to_string(),
        }
    }
}

struct SettingsWindowView {
    username_input: Entity<InputState>,
    group_input: Entity<InputState>,
    settings_scroll_handle: ScrollHandle,
    active_section: SettingsSection,
    username: String,
    group: String,
    language: LanguageEncoding,
    ui_language: UiLanguage,
    close_behavior: CloseBehavior,
    theme: ThemeMode,
    /// 持久化失败等全局错误；为空时左栏底部展示“更改自动保存”提示。
    status_text: String,
    status_is_error: bool,
    /// 昵称行内校验错误（为空表示通过）。
    profile_error: String,
    /// 资料存在尚未落盘的编辑（失焦/回车提交，关窗时兜底）。
    profile_dirty: bool,
    app_state: Arc<app_state::AppState>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsWindowView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config = logic::get_config();
        let username = config.user.username;
        let group = config.user.group;
        let language = config.language;
        let ui_language = config.ui_language;
        let close_behavior = config.close_behavior;
        let theme = config.theme;
        let app_state = cx.global::<app_state::AppStateGlobal>().arc().clone();

        let username_input = cx
            .new(|cx| InputState::new(window, cx).placeholder(t!("settings.username").to_string()));
        let group_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t!("settings.group").to_string()));

        username_input.update(cx, |state, cx| state.set_value(&username, window, cx));
        group_input.update(cx, |state, cx| state.set_value(&group, window, cx));

        let mut this = Self {
            username_input,
            group_input,
            settings_scroll_handle: ScrollHandle::default(),
            active_section: SettingsSection::default(),
            username,
            group,
            language,
            ui_language,
            close_behavior,
            theme,
            status_text: String::new(),
            status_is_error: false,
            profile_error: String::new(),
            profile_dirty: false,
            app_state,
            _subscriptions: Vec::new(),
        };

        let username_sub = cx.subscribe_in(
            &this.username_input,
            window,
            |this, input_state, event, _, cx| match event {
                InputEvent::Change => {
                    this.username = input_state.read(cx).value().to_string();
                    this.profile_dirty = true;
                    if !this.username.trim().is_empty() && !this.profile_error.is_empty() {
                        this.profile_error.clear();
                    }
                    cx.notify();
                }
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    this.commit_profile(cx);
                }
                _ => {}
            },
        );
        this._subscriptions.push(username_sub);

        let group_sub = cx.subscribe_in(
            &this.group_input,
            window,
            |this, input_state, event, _, cx| match event {
                InputEvent::Change => {
                    this.group = input_state.read(cx).value().to_string();
                    this.profile_dirty = true;
                    cx.notify();
                }
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    this.commit_profile(cx);
                }
                _ => {}
            },
        );
        this._subscriptions.push(group_sub);

        // 打开设置窗时按当前偏好 + 窗口外观校准一次；跟随系统时监听外观变化。
        crate::chat_shell::apply_theme_mode(theme, Some(window), cx);
        let appearance_entity = cx.entity().downgrade();
        let appearance_sub = window.observe_window_appearance(move |window, app| {
            let current = logic::get_config().theme;
            if current == ThemeMode::System {
                crate::chat_shell::apply_theme_mode(current, Some(window), app);
                if let Some(entity) = appearance_entity.upgrade() {
                    let _ = entity.update(app, |_view, cx| cx.notify());
                }
            }
        });
        this._subscriptions.push(appearance_sub);

        this
    }

    /// 以当前内存中的全部设置一次性落盘并广播（“选择即生效”模式）。
    fn persist(&mut self, cx: &mut Context<Self>) {
        let username = self.username.trim().to_string();
        let group = self.group.trim().to_string();
        if username.is_empty() {
            self.profile_error = t!("status.username_required").to_string();
            cx.notify();
            return;
        }
        match logic::save_settings(
            username,
            group,
            self.language,
            self.ui_language,
            self.close_behavior,
            self.theme,
            &self.app_state,
        ) {
            Ok(()) => {
                self.profile_error.clear();
                self.status_text.clear();
                self.status_is_error = false;
                self.profile_dirty = false;
            }
            Err(error) => {
                self.status_text = t!("status.save_failed", error = error).to_string();
                self.status_is_error = true;
            }
        }
        cx.notify();
    }

    /// 昵称/分组失焦或回车时提交资料；昵称为空仅显示行内错误，不写入。
    fn commit_profile(&mut self, cx: &mut Context<Self>) {
        let username = self.username.trim().to_string();
        if username.is_empty() {
            self.profile_error = t!("status.username_required").to_string();
            cx.notify();
            return;
        }
        self.profile_error.clear();
        if self.profile_dirty {
            self.persist(cx);
        }
    }

    /// 点击左侧菜单：立即给出高亮反馈，并把对应分区滚动到视口顶部。
    fn select_section(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.active_section = section;
        self.settings_scroll_handle
            .scroll_to_top_of_item(section.index());
        cx.notify();
    }

    /// 滚动联动（scroll-spy）：按各分区顶部相对视口激活线的位置推导分类。
    fn spy_section(&self) -> SettingsSection {
        let sections = SettingsSection::all();
        let handle = &self.settings_scroll_handle;
        let offset_y = handle.offset().y;
        let max_offset_y = handle.max_offset().y;

        // 已滚到最底部时直接高亮最后一项（末尾分区内容可能偏短）。
        if max_offset_y > px(0.) && offset_y <= -max_offset_y + px(2.) {
            return SettingsSection::Language;
        }

        // 激活线位于视口顶下方约 80px：分区顶部（含滚动偏移）越过该线即激活，
        // 这样标题进入视口上部时菜单就切换，不必等到标题贴到视口最顶端。
        let activation_line = handle.bounds().top() + px(80.);
        for section in sections.iter().rev() {
            if let Some(bounds) = handle.bounds_for_item(section.index()) {
                let actual_top = bounds.top() + offset_y;
                if actual_top <= activation_line {
                    return *section;
                }
            }
        }

        // 首帧布局尚未生成 child bounds 时的兜底。
        sections[handle.top_item().min(sections.len() - 1)]
    }

    fn set_encoding(&mut self, language: LanguageEncoding, cx: &mut Context<Self>) {
        if self.language == language {
            return;
        }
        self.language = language;
        self.persist(cx);
    }

    fn set_ui_language(&mut self, ui_language: UiLanguage, cx: &mut Context<Self>) {
        if self.ui_language == ui_language {
            return;
        }
        self.ui_language = ui_language;
        // persist 内的 save_settings 会统一切换 rust_i18n locale 并广播。
        self.persist(cx);
    }

    fn set_close_behavior(&mut self, close_behavior: CloseBehavior, cx: &mut Context<Self>) {
        if self.close_behavior == close_behavior {
            return;
        }
        self.close_behavior = close_behavior;
        self.persist(cx);
    }

    /// 切换白天/深色/跟随系统：立即换肤（本窗口 + 全局组件主题），再落盘广播。
    fn set_theme(&mut self, theme: ThemeMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.theme == theme {
            return;
        }
        self.theme = theme;
        crate::chat_shell::apply_theme_mode(theme, Some(window), cx);
        self.persist(cx);
    }
}

impl Drop for SettingsWindowView {
    fn drop(&mut self) {
        // 关窗时焦点可能仍停在输入框而未触发 Blur，对未提交的合法资料兜底落盘一次。
        if self.profile_dirty && !self.username.trim().is_empty() {
            let _ = logic::save_settings(
                self.username.trim().to_string(),
                self.group.trim().to_string(),
                self.language,
                self.ui_language,
                self.close_behavior,
                self.theme,
                &self.app_state,
            );
        }
    }
}

fn field_label(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .px_1()
        .text_xs()
        .font_semibold()
        .text_color(ds::TEXT_MUTED())
        .child(text.into())
}

fn settings_card() -> Div {
    div()
        .v_flex()
        .gap_3()
        .p_5()
        .rounded(ds::R_CARD)
        .bg(ds::CARD_BG())
        .border_1()
        .border_color(ds::HAIRLINE())
        .shadow_sm()
}

fn choice_button(
    id: &'static str,
    label: String,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let button = Button::new(id).small().label(label).on_click(on_click);
    if selected {
        button.primary()
    } else {
        button.ghost()
    }
}

impl Render for SettingsWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 滚动后重绘时按滚动位置静默校正左侧高亮（滚轮由下方 on_scroll
        // 触发 notify；拖拽滚动条时 gpui-base 会主动 notify 本视图）。
        self.active_section = self.spy_section();

        let viewport_height = window.viewport_size().height;
        // 四个分区必须是滚动容器的直接子元素，顺序与 SettingsSection::index 对齐。
        let sections = SettingsSection::all()
            .into_iter()
            .map(|section| self.render_section(section, viewport_height, cx))
            .collect::<Vec<_>>();

        div()
            .v_flex()
            .size_full()
            .min_h_0()
            .bg(ds::APP_BG())
            .child(crate::chat_shell::secondary_chrome_title_bar(
                t!("settings.title").to_string(),
                IconName::Settings,
            ))
            .child(
                div()
                    .h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.render_nav(cx))
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .relative()
                            .child(
                                div()
                                    .id("settings-scroll")
                                    .v_flex()
                                    .size_full()
                                    .track_scroll(&self.settings_scroll_handle)
                                    .overflow_y_scroll()
                                    .on_scroll(cx.listener(|this, _, _, cx| {
                                        // 滚轮滚动：立即按新偏移校正高亮并请求重绘。
                                        this.active_section = this.spy_section();
                                        cx.notify();
                                    }))
                                    .children(sections),
                            )
                            // 滚动条作为滚动容器的兄弟覆盖层，避免其成为滚动
                            // 容器的直接子元素而污染 top_item 的分区索引。
                            .child(
                                div().absolute().inset_0().child(Scrollbar::vertical(
                                    &self.settings_scroll_handle,
                                )),
                            )
                            .when(!self.status_text.is_empty(), |this| {
                                this.child(self.render_error_bar())
                            }),
                    ),
            )
    }
}

impl SettingsWindowView {
    /// 左侧分类菜单；底部常驻“更改自动保存”提示。
    fn render_nav(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .v_flex()
            .w(px(200.))
            .flex_none()
            .h_full()
            .px_3()
            .py_4()
            .gap_1()
            .border_r_1()
            .border_color(ds::HAIRLINE())
            .bg(ds::PANEL_BG())
            .children(SettingsSection::all().into_iter().map(|section| {
                let selected = self.active_section == section;
                div()
                    .id(section.nav_id())
                    .h(px(36.))
                    .w_full()
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .rounded(ds::R_CHIP)
                    .cursor_pointer()
                    .text_size(px(13.))
                    .when(selected, |this| {
                        this.bg(ds::SURFACE_RAISED())
                            .text_color(ds::TEXT_STRONG())
                            .font_semibold()
                    })
                    .when(!selected, |this| {
                        this.text_color(ds::TEXT_MUTED()).hover(|this| {
                            this.bg(ds::ROW_HOVER()).text_color(ds::TEXT())
                        })
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_section(section, cx);
                    }))
                    .child(
                        Icon::new(section.icon())
                            .size(px(16.))
                            .flex_none()
                            .text_color(if selected {
                                ds::BRAND_HOVER()
                            } else {
                                ds::TEXT_FAINT()
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(section.nav_title()),
                    )
            }))
            .child(
                div()
                    .mt_auto()
                    .px_2()
                    .pt_3()
                    .h_flex()
                    .gap_2()
                    .items_start()
                    .child(
                        Icon::new(IconName::Info)
                            .size(px(13.))
                            .mt(px(2.))
                            .flex_none()
                            .text_color(ds::TEXT_FAINT()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(ds::TEXT_FAINT())
                            .child(t!("settings.auto_save_hint").to_string()),
                    ),
            )
    }

    /// 滚动页中的一个完整分区：大标题 + 对应卡片。
    ///
    /// 该节点是 `#settings-scroll` 的直接子元素，其索引需与
    /// [`SettingsSection::index`] 一致，滚动定位与 scroll-spy 都依赖这一点。
    fn render_section(
        &mut self,
        section: SettingsSection,
        viewport_height: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_last = section.index() == SettingsSection::all().len() - 1;
        // 最后一个分区末尾留出约半个视口的滚动余量，保证“语言与编码”标题
        // 也能滚到激活线/视口顶部，scroll-spy 与菜单定位才不会在末尾失效。
        let bottom_padding = if is_last {
            px((viewport_height.as_f32() * 0.55).max(180.))
        } else {
            px(32.)
        };
        div()
            .v_flex()
            .w_full()
            .flex_none()
            .child(
                div()
                    .v_flex()
                    .w_full()
                    .max_w(px(560.))
                    .mx_auto()
                    .px_6()
                    .pt_6()
                    .pb(bottom_padding)
                    .child(self.render_section_header(section))
                    .child(self.render_section_content(section, cx)),
            )
            .into_any_element()
    }

    /// 分区大标题。
    fn render_section_header(&self, section: SettingsSection) -> impl IntoElement + use<> {
        div()
            .v_flex()
            .gap_1()
            .mb_4()
            .child(
                div()
                    .text_base()
                    .font_bold()
                    .text_color(ds::TEXT_STRONG())
                    .child(section.title()),
            )
    }

    fn render_section_content(
        &mut self,
        section: SettingsSection,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match section {
            SettingsSection::Profile => self.render_profile().into_any_element(),
            SettingsSection::General => self.render_general(cx).into_any_element(),
            SettingsSection::Appearance => self.render_appearance(cx).into_any_element(),
            SettingsSection::Language => self.render_language(cx).into_any_element(),
        }
    }

    /// 个人资料：昵称（带行内校验）+ 分组；失焦/回车自动保存。
    fn render_profile(&mut self) -> Div {
        let profile_error = self.profile_error.clone();
        settings_card()
            .child(field_label(t!("settings.username").to_string()))
            .child(Input::new(&self.username_input))
            .when(!profile_error.is_empty(), |card| {
                card.child(
                    div()
                        .px_1()
                        .text_xs()
                        .text_color(ds::DANGER())
                        .child(profile_error),
                )
            })
            .child(field_label(t!("settings.group").to_string()))
            .child(Input::new(&self.group_input))
    }

    /// 通用：关闭按钮行为。
    fn render_general(&mut self, cx: &mut Context<Self>) -> Div {
        settings_card()
            .child(field_label(t!("settings.close_behavior").to_string()))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(choice_button(
                        "close-ask",
                        t!("settings.close_ask").to_string(),
                        self.close_behavior == CloseBehavior::Ask,
                        cx.listener(|this, _, _, cx| {
                            this.set_close_behavior(CloseBehavior::Ask, cx);
                        }),
                    ))
                    .child(choice_button(
                        "close-tray",
                        t!("settings.close_tray").to_string(),
                        self.close_behavior == CloseBehavior::Tray,
                        cx.listener(|this, _, _, cx| {
                            this.set_close_behavior(CloseBehavior::Tray, cx);
                        }),
                    ))
                    .child(choice_button(
                        "close-exit",
                        t!("settings.close_exit").to_string(),
                        self.close_behavior == CloseBehavior::Exit,
                        cx.listener(|this, _, _, cx| {
                            this.set_close_behavior(CloseBehavior::Exit, cx);
                        }),
                    )),
            )
    }

    /// 外观：白天浅色 / 深色 / 跟随系统，选择即即时换肤并保存。
    fn render_appearance(&mut self, cx: &mut Context<Self>) -> Div {
        settings_card()
            .child(field_label(t!("settings.theme").to_string()))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(choice_button(
                        "theme-light",
                        t!("settings.theme_light").to_string(),
                        self.theme == ThemeMode::Light,
                        cx.listener(|this, _, window, cx| {
                            this.set_theme(ThemeMode::Light, window, cx);
                        }),
                    ))
                    .child(choice_button(
                        "theme-dark",
                        t!("settings.theme_dark").to_string(),
                        self.theme == ThemeMode::Dark,
                        cx.listener(|this, _, window, cx| {
                            this.set_theme(ThemeMode::Dark, window, cx);
                        }),
                    ))
                    .child(choice_button(
                        "theme-system",
                        t!("settings.theme_system").to_string(),
                        self.theme == ThemeMode::System,
                        cx.listener(|this, _, window, cx| {
                            this.set_theme(ThemeMode::System, window, cx);
                        }),
                    )),
            )
            .child(
                div()
                    .px_1()
                    .text_xs()
                    .text_color(ds::TEXT_FAINT())
                    .child(t!("settings.theme_hint").to_string()),
            )
    }

    /// 语言与编码：界面语言 + 消息编码。
    fn render_language(&mut self, cx: &mut Context<Self>) -> Div {
        div()
            .v_flex()
            .gap_4()
            .child(
                settings_card()
                    .child(field_label(t!("settings.ui_language").to_string()))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(choice_button(
                                "ui-lang-zh-cn",
                                t!("settings.ui_language_zh_cn").to_string(),
                                self.ui_language == UiLanguage::ZhCn,
                                cx.listener(|this, _, _, cx| {
                                    this.set_ui_language(UiLanguage::ZhCn, cx);
                                }),
                            ))
                            .child(choice_button(
                                "ui-lang-en",
                                t!("settings.ui_language_en").to_string(),
                                self.ui_language == UiLanguage::En,
                                cx.listener(|this, _, _, cx| {
                                    this.set_ui_language(UiLanguage::En, cx);
                                }),
                            )),
                    ),
            )
            .child(
                settings_card()
                    .child(field_label(t!("settings.encoding").to_string()))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(choice_button(
                                "lang-utf8",
                                "UTF-8".to_string(),
                                self.language == LanguageEncoding::Utf8,
                                cx.listener(|this, _, _, cx| {
                                    this.set_encoding(LanguageEncoding::Utf8, cx);
                                }),
                            ))
                            .child(choice_button(
                                "lang-gb18030",
                                "GB18030".to_string(),
                                self.language == LanguageEncoding::Gb18030,
                                cx.listener(|this, _, _, cx| {
                                    this.set_encoding(LanguageEncoding::Gb18030, cx);
                                }),
                            )),
                    ),
            )
    }

    /// 右栏底部全局错误条（如配置写入失败）。
    fn render_error_bar(&self) -> impl IntoElement + use<> {
        div()
            .flex_none()
            .w_full()
            .border_t_1()
            .border_color(ds::HAIRLINE())
            .bg(ds::CARD_BG())
            .px_6()
            .py_3()
            .child(
                div()
                    .w_full()
                    .max_w(px(560.))
                    .mx_auto()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(ds::DANGER())
                    .child(
                        Icon::new(IconName::Info)
                            .size(px(14.))
                            .flex_none()
                            .text_color(ds::DANGER()),
                    )
                    .child(self.status_text.clone()),
            )
    }
}

/// 打开设置窗口；若已存在则激活已有窗口。标题栏头像与 rail 设置项共用。
pub(crate) fn open_settings_window(window: &mut Window, cx: &mut App) {
    // 未初始化时自动插入默认值，避免 global_mut 崩溃（GPUI Global 需先 set）。
    let existing = cx.default_global::<SettingsWindowHandle>().0;
    if let Some(handle) = existing {
        if handle
            .update(cx, |_, window, _| {
                window.activate_window();
            })
            .is_ok()
        {
            return;
        }
        // 窗口已销毁，清掉陈旧句柄后重新打开。
        cx.default_global::<SettingsWindowHandle>().0 = None;
    }
    let main_size = window.viewport_size();
    // 主从双栏需要比原单栏卡片更宽的默认尺寸：取主窗 54%，并钳制在
    // 640~880px；高度取主窗 88%，高分大屏上再钳制最大高度，避免窗口过高。
    let settings_w = main_size.width * 0.54;
    let settings_w = if settings_w < px(640.) {
        px(640.)
    } else if settings_w > px(880.) {
        px(880.)
    } else {
        settings_w
    };
    let settings_h = main_size.height * 0.88;
    let settings_h = if settings_h > px(860.) {
        px(860.)
    } else {
        settings_h
    };
    let settings_size = size(settings_w, settings_h);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, settings_size, cx)),
        // 与 gpui-component TitleBar 配套：无边框自绘标题栏 + 自有拖拽。
        ..TitleBar::window_options()
    };

    let open_task = cx.open_window(options, |window, cx| {
        let view = cx.new(|cx| SettingsWindowView::new(window, cx));
        cx.new(|cx| Root::new(view, window, cx))
    });
    cx.spawn(async move |cx| {
        if let Ok(handle) = open_task.await {
            let _ = cx.update(|cx| {
                cx.default_global::<SettingsWindowHandle>().0 = Some(handle.into());
            });
        }
    })
    .detach();
}

/// rusty-teams rail 导航项：20px 图标 + 10.5px 小字纵向排列；
/// 选中态为 surface_raised 圆角块 + 暖橙图标文字，未读用橙色圆点/数字角标。
fn rail_nav_item(
    id: &'static str,
    icon: IconName,
    label: String,
    selected: bool,
    badge: u32,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .w(px(56.))
        .h(px(50.))
        .flex_none()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(3.))
        .rounded(px(8.))
        .cursor_pointer()
        .when(selected, |this| {
            this.bg(ds::SURFACE_RAISED())
                .text_color(ds::ON_RAIL_ACTIVE())
        })
        .when(!selected, |this| {
            this.text_color(ds::ON_RAIL()).hover(|this| {
                this.bg(ds::ROW_HOVER())
                    .text_color(ds::TEXT_STRONG())
            })
        })
        .active(|this| this.bg(ds::BRAND_SOFT_STRONG()))
        .on_click(on_click)
        .child(
            div()
                .relative()
                .size(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .child(Icon::new(icon).size(px(20.)))
                .when(badge > 0, |this| {
                    let text = if badge > 99 {
                        "99+".to_string()
                    } else {
                        badge.to_string()
                    };
                    this.child(
                        div()
                            .absolute()
                            .top(px(-5.))
                            .right(px(-9.))
                            .min_w(px(15.))
                            .h(px(15.))
                            .px(px(3.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(ds::BRAND())
                            .text_color(ds::ON_BRAND())
                            .text_size(px(9.))
                            .font_bold()
                            .child(text),
                    )
                }),
        )
        .child(
            div()
                .text_size(px(10.5))
                .when(selected, |this| this.font_semibold())
                .child(label),
        )
}

impl ChatShell {
    /// 标题栏右侧本人头像（带在线点），点击打开设置窗口。
    pub(super) fn render_title_trailing(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let username = logic::get_config().user.username;
        let (avatar_bg, avatar_fg) = ds::avatar_palette(&username);

        div()
            .id("title-self-avatar")
            .relative()
            .size(px(30.))
            .flex_none()
            .mr(px(4.))
            .rounded_full()
            .cursor_pointer()
            .hover(|this| this.bg(ds::ROW_HOVER()))
            .on_click(cx.listener(|_, _, window, cx| {
                open_settings_window(window, cx);
            }))
            .child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(avatar_bg)
                    .text_color(avatar_fg)
                    .text_size(px(12.))
                    .font_semibold()
                    .child(ds::initial_of(&username)),
            )
            .child(
                div()
                    .absolute()
                    .right(px(-1.))
                    .bottom(px(-1.))
                    .size(px(10.))
                    .rounded_full()
                    .bg(ds::SUCCESS())
                    .border_2()
                    .border_color(ds::APP_BG()),
            )
    }

    pub(super) fn render_sidebar(&self, _cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .v_flex()
            .w(px(68.))
            .h_full()
            .flex_none()
            .items_center()
            .pt(px(10.))
            .pb(px(10.))
            .gap(px(4.))
            .bg(ds::RAIL_BG())
            .border_r_1()
            .border_color(ds::HAIRLINE())
            .child(rail_nav_item(
                "nav-chats",
                IconName::MessageSquare,
                t!("app.conversation").to_string(),
                true,
                0,
                |_: &ClickEvent, _: &mut Window, _: &mut App| {},
            ))
            .child(div().flex_1().w_full())
            .child(rail_nav_item(
                "settings",
                IconName::Settings,
                t!("settings.title").to_string(),
                false,
                0,
                |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    open_settings_window(window, cx);
                },
            ))
    }
}
