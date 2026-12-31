use std::sync::Arc;

use super::ChatShell;
use crate::app_state;
use crate::chat_shell::design as ds;
use crate::config::{
    CloseBehavior, LanguageEncoding, McpClientConfig, McpClientRole, McpConfig, ThemeMode,
    UiLanguage,
};
use crate::logic;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Icon, Root, Sizable, StyledExt, TitleBar,
    button::{Button, ButtonVariants},
    clipboard::Clipboard,
    input::{Input, InputEvent, InputState},
    scroll::Scrollbar,
    switch::Switch,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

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
    Mcp,
}

impl SettingsSection {
    fn all() -> [SettingsSection; 5] {
        [
            SettingsSection::Profile,
            SettingsSection::General,
            SettingsSection::Appearance,
            SettingsSection::Language,
            SettingsSection::Mcp,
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
            SettingsSection::Mcp => 4,
        }
    }

    fn nav_id(self) -> &'static str {
        match self {
            SettingsSection::Profile => "settings-nav-profile",
            SettingsSection::General => "settings-nav-general",
            SettingsSection::Appearance => "settings-nav-appearance",
            SettingsSection::Language => "settings-nav-language",
            SettingsSection::Mcp => "settings-nav-mcp",
        }
    }

    fn icon(self) -> IconName {
        match self {
            SettingsSection::Profile => IconName::User,
            SettingsSection::General => IconName::SlidersHorizontal,
            SettingsSection::Appearance => IconName::Palette,
            SettingsSection::Language => IconName::Languages,
            SettingsSection::Mcp => IconName::Server,
        }
    }

    fn title(self) -> String {
        match self {
            SettingsSection::Profile => t!("settings.section_profile").to_string(),
            SettingsSection::General => t!("settings.section_general").to_string(),
            SettingsSection::Appearance => t!("settings.section_appearance").to_string(),
            SettingsSection::Language => t!("settings.section_language").to_string(),
            SettingsSection::Mcp => t!("settings.section_mcp").to_string(),
        }
    }

    /// 左栏窄菜单使用的短名称（右栏页标题仍用完整 [`title`]）。
    fn nav_title(self) -> String {
        match self {
            SettingsSection::Profile => t!("settings.section_profile").to_string(),
            SettingsSection::General => t!("settings.section_general").to_string(),
            SettingsSection::Appearance => t!("settings.section_appearance").to_string(),
            SettingsSection::Language => t!("settings.section_language_nav").to_string(),
            SettingsSection::Mcp => t!("settings.section_mcp_nav").to_string(),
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
    // ── MCP 对外服务分区 ──────────────────────────────────────────────
    /// MCP 配置的工作副本；每个动作都重新读盘只覆盖 `mcp` 段后落盘。
    mcp: McpConfig,
    mcp_port_input: Entity<InputState>,
    mcp_new_name_input: Entity<InputState>,
    mcp_peers_input: Entity<InputState>,
    mcp_rate_read_input: Entity<InputState>,
    mcp_rate_write_input: Entity<InputState>,
    mcp_max_mb_input: Entity<InputState>,
    /// 仅在创建/重置 token 后在 UI 内存中展示一次的明文：(client_id, token)。
    mcp_revealed: Option<(String, String)>,
    /// “接入 JSON”卡片当前选中的客户端 id；None 时按 reveal/首个客户端回退。
    mcp_config_client: Option<String>,
    /// MCP 分区内联反馈（成功提示或校验/落盘错误）。
    mcp_notice: String,
    mcp_notice_error: bool,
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

        // MCP 分区输入控件：数值/列表用单行 Input，在按钮或回车时解析提交。
        let mcp = config.mcp.clone();
        let mcp_port_input = cx.new(|cx| InputState::new(window, cx));
        mcp_port_input.update(cx, |state, cx| {
            state.set_value(mcp.port.to_string(), window, cx)
        });
        let mcp_new_name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("settings.mcp_new_name_placeholder").to_string())
        });
        let mcp_peers_input = cx.new(|cx| InputState::new(window, cx));
        mcp_peers_input.update(cx, |state, cx| {
            state.set_value(mcp.allowed_peers.join(", "), window, cx)
        });
        let mcp_rate_read_input = cx.new(|cx| InputState::new(window, cx));
        mcp_rate_read_input.update(cx, |state, cx| {
            state.set_value(mcp.rate_read_per_min.to_string(), window, cx)
        });
        let mcp_rate_write_input = cx.new(|cx| InputState::new(window, cx));
        mcp_rate_write_input.update(cx, |state, cx| {
            state.set_value(mcp.rate_write_per_min.to_string(), window, cx)
        });
        let mcp_max_mb_input = cx.new(|cx| InputState::new(window, cx));
        mcp_max_mb_input.update(cx, |state, cx| {
            state.set_value(mcp.max_file_mb.to_string(), window, cx)
        });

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
            mcp,
            mcp_port_input,
            mcp_new_name_input,
            mcp_peers_input,
            mcp_rate_read_input,
            mcp_rate_write_input,
            mcp_max_mb_input,
            mcp_revealed: None,
            mcp_config_client: None,
            mcp_notice: String::new(),
            mcp_notice_error: false,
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
            return SettingsSection::Mcp;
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

/// MCP 分区内每张卡片的小标题：语义图标 + 加粗标题。
fn mcp_card_title(icon: IconName, text: String) -> Div {
    div()
        .h_flex()
        .items_center()
        .gap_2()
        .child(
            Icon::new(icon)
                .size(px(15.))
                .flex_none()
                .text_color(ds::BRAND_HOVER()),
        )
        .child(
            div()
                .text_sm()
                .font_bold()
                .text_color(ds::TEXT_STRONG())
                .child(text),
        )
}

/// 构造主流 MCP 客户端（Trae / Cline 等）通用的 Streamable HTTP 接入片段，
/// 形如 `{"mcpServers":{"gpui-ipmsg":{"url":...,"headers":{...}}}}`。
/// `token` 传占位符时生成待补全的模板；传真实明文时生成可直接粘贴的完整配置。
fn mcp_connect_json(port: u16, token: &str) -> String {
    let value = serde_json::json!({
        "mcpServers": {
            "gpui-ipmsg": {
                "url": format!("http://127.0.0.1:{port}/mcp"),
                "headers": {
                    "Authorization": format!("Bearer {token}"),
                },
            },
        },
    });
    serde_json::to_string_pretty(&value).unwrap_or_default()
}

impl Render for SettingsWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 原生标题（任务栏 / Alt+Tab）跟随当前界面语言。
        crate::chat_shell::sync_native_title(
            window,
            &format!("{} - {}", t!("settings.title"), t!("app.brand")),
        );
        // 滚动后重绘时按滚动位置静默校正左侧高亮（滚轮由下方 on_scroll
        // 触发 notify；拖拽滚动条时 gpui-base 会主动 notify 本视图）。
        self.active_section = self.spy_section();

        let viewport_height = window.viewport_size().height;
        // 五个分区必须是滚动容器的直接子元素，顺序与 SettingsSection::index 对齐。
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
                                div()
                                    .absolute()
                                    .inset_0()
                                    .child(Scrollbar::vertical(&self.settings_scroll_handle)),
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
                        this.text_color(ds::TEXT_MUTED())
                            .hover(|this| this.bg(ds::ROW_HOVER()).text_color(ds::TEXT()))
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
        div().v_flex().gap_1().mb_4().child(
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
            SettingsSection::Mcp => self.render_mcp(cx).into_any_element(),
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

    // ───────────────────────── MCP 分区：动作 ─────────────────────────

    /// 读取 Hub 当前运行状态；Hub 尚未初始化（如测试/极早期）时回退到配置端口。
    fn mcp_status_snapshot(&self) -> crate::mcp::McpStatus {
        crate::mcp::hub()
            .map(|hub| hub.status())
            .unwrap_or_else(|| crate::mcp::McpStatus {
                running: false,
                url: None,
                port: self.mcp.port,
                last_error: None,
            })
    }

    /// 落盘 MCP 段：重新从磁盘读完整配置、只替换 `mcp`，避免覆盖资料/外观等
    /// 尚未保存的表单；随后热应用到 Hub 并异步调和监听，完成后刷新状态。
    fn commit_mcp(&mut self, cx: &mut Context<Self>) {
        let mut disk = crate::config::load_config();
        disk.mcp = self.mcp.clone();
        if let Err(error) = crate::config::save_config(&disk) {
            self.mcp_notice = t!("settings.mcp_save_failed", error = error.to_string()).to_string();
            self.mcp_notice_error = true;
            cx.notify();
            return;
        }
        self.mcp_notice_error = false;
        if let Some(hub) = crate::mcp::hub() {
            hub.apply_config(self.mcp.clone());
            // reconcile 内部会 bind TcpListener / tokio::time::timeout，必须在
            // Tokio runtime 上执行；GPUI 的 cx.spawn 跑在 UI executor 上，直接
            // await 会在主线程 panic（there is no reactor running）。
            hub.request_reconcile();
            cx.spawn(async move |this, cx| {
                let timer = cx
                    .background_executor()
                    .timer(std::time::Duration::from_millis(600));
                timer.await;
                let _ = this.update(cx, |_view, cx| cx.notify());
            })
            .detach();
        }
        cx.notify();
    }

    fn mcp_set_notice(&mut self, text: String, is_error: bool, cx: &mut Context<Self>) {
        self.mcp_notice = text;
        self.mcp_notice_error = is_error;
        cx.notify();
    }

    fn mcp_toggle_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.mcp.enabled == enabled {
            return;
        }
        self.mcp.enabled = enabled;
        self.commit_mcp(cx);
    }

    fn mcp_apply_port(&mut self, cx: &mut Context<Self>) {
        let raw = self.mcp_port_input.read(cx).value().trim().to_string();
        match raw.parse::<u16>() {
            Ok(port) if port > 0 => {
                self.mcp.port = port;
                self.mcp_set_notice(t!("settings.mcp_saved").to_string(), false, cx);
                self.commit_mcp(cx);
            }
            _ => self.mcp_set_notice(t!("settings.mcp_port_invalid").to_string(), true, cx),
        }
    }

    fn mcp_add_client(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.mcp_new_name_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.mcp_set_notice(t!("settings.mcp_name_required").to_string(), true, cx);
            return;
        }
        let (id, token) = crate::mcp::auth::generate_credentials();
        let token_hash = crate::mcp::auth::hash_token(&token);
        let created_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        self.mcp.clients.push(McpClientConfig {
            id: id.clone(),
            name,
            token_hash,
            role: McpClientRole::Full,
            enabled: true,
            created_at,
        });
        self.mcp_revealed = Some((id, token));
        self.mcp_new_name_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.commit_mcp(cx);
    }

    fn mcp_toggle_client(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(client) = self.mcp.clients.iter_mut().find(|c| c.id == id) {
            client.enabled = !client.enabled;
        }
        self.commit_mcp(cx);
    }

    fn mcp_set_role(&mut self, id: &str, role: McpClientRole, cx: &mut Context<Self>) {
        if let Some(client) = self.mcp.clients.iter_mut().find(|c| c.id == id) {
            client.role = role;
        }
        self.commit_mcp(cx);
    }

    /// 重置 token：保留客户端 id/名称/角色，仅替换哈希并一次性展示新明文。
    fn mcp_reset_token(&mut self, id: &str, cx: &mut Context<Self>) {
        let (new_id, token) = crate::mcp::auth::generate_credentials();
        let _ = new_id;
        let token_hash = crate::mcp::auth::hash_token(&token);
        if let Some(client) = self.mcp.clients.iter_mut().find(|c| c.id == id) {
            client.token_hash = token_hash;
        }
        self.mcp_revealed = Some((id.to_string(), token));
        self.commit_mcp(cx);
    }

    fn mcp_delete_client(&mut self, id: &str, cx: &mut Context<Self>) {
        self.mcp.clients.retain(|c| c.id != id);
        if self
            .mcp_revealed
            .as_ref()
            .is_some_and(|(revealed_id, _)| revealed_id == id)
        {
            self.mcp_revealed = None;
        }
        if self.mcp_config_client.as_deref() == Some(id) {
            self.mcp_config_client = None;
        }
        self.commit_mcp(cx);
    }

    fn mcp_apply_peers(&mut self, cx: &mut Context<Self>) {
        let raw = self.mcp_peers_input.read(cx).value().to_string();
        let rules: Vec<String> = raw
            .split([',', '，', '\n', '\r', '\t'])
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_string)
            .collect();
        if rules.is_empty() {
            self.mcp_set_notice(t!("settings.mcp_peers_invalid").to_string(), true, cx);
            return;
        }
        self.mcp.allowed_peers = rules;
        self.mcp_set_notice(t!("settings.mcp_policy_saved").to_string(), false, cx);
        self.commit_mcp(cx);
    }

    fn mcp_apply_limits(&mut self, cx: &mut Context<Self>) {
        let read = self
            .mcp_rate_read_input
            .read(cx)
            .value()
            .trim()
            .parse::<u32>();
        let write = self
            .mcp_rate_write_input
            .read(cx)
            .value()
            .trim()
            .parse::<u32>();
        let max_mb = self.mcp_max_mb_input.read(cx).value().trim().parse::<u64>();
        match (read, write, max_mb) {
            (Ok(read), Ok(write), Ok(max_mb)) if max_mb > 0 => {
                self.mcp.rate_read_per_min = read;
                self.mcp.rate_write_per_min = write;
                self.mcp.max_file_mb = max_mb;
                self.mcp_set_notice(t!("settings.mcp_policy_saved").to_string(), false, cx);
                self.commit_mcp(cx);
            }
            _ => self.mcp_set_notice(t!("settings.mcp_limits_invalid").to_string(), true, cx),
        }
    }

    fn mcp_remove_root(&mut self, root: &str, cx: &mut Context<Self>) {
        self.mcp.allowed_roots.retain(|item| item != root);
        self.commit_mcp(cx);
    }

    /// 选择文件夹加入白名单；rfd 必须在 GPUI 窗口的异步上下文里弹出。
    fn mcp_pick_root(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let Some(folder) = rfd::AsyncFileDialog::new().pick_folder().await else {
                return;
            };
            let path = folder.path().to_string_lossy().to_string();
            let _ = this.update(cx, |view, cx| {
                if !view.mcp.allowed_roots.iter().any(|item| item == &path) {
                    view.mcp.allowed_roots.push(path);
                    view.mcp_set_notice(t!("settings.mcp_root_added").to_string(), false, cx);
                    view.commit_mcp(cx);
                }
            });
        })
        .detach();
    }

    /// 在资源管理器中定位审计 JSONL；文件尚未生成时打开其所在目录。
    fn mcp_open_audit(&mut self) {
        let path = crate::mcp::audit::AuditLogger::default_path();
        if path.exists() {
            logic::open_in_folder(path.to_string_lossy().to_string(), false);
        } else if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
            logic::open_in_folder(parent.to_string_lossy().to_string(), true);
        }
    }

    // ───────────────────────── MCP 分区：渲染 ─────────────────────────

    fn render_mcp(&mut self, cx: &mut Context<Self>) -> Div {
        let status = self.mcp_status_snapshot();
        let audit_path = crate::mcp::audit::AuditLogger::default_path()
            .to_string_lossy()
            .to_string();

        div()
            .v_flex()
            .gap_4()
            .w_full()
            .when(!self.mcp_notice.is_empty(), |this| {
                this.child(self.render_mcp_notice())
            })
            .child(self.render_mcp_service(&status, cx))
            .child(self.render_mcp_connect(cx))
            .child(self.render_mcp_clients(cx))
            .child(self.render_mcp_policy(cx))
            .child(self.render_mcp_audit(&audit_path, cx))
    }

    fn render_mcp_notice(&self) -> Div {
        let is_error = self.mcp_notice_error;
        let color = if is_error {
            ds::DANGER()
        } else {
            ds::SUCCESS()
        };
        div()
            .h_flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .rounded(ds::R_CHIP)
            .bg(ds::SURFACE_RAISED())
            .border_1()
            .border_color(ds::HAIRLINE())
            .child(
                Icon::new(if is_error {
                    IconName::TriangleAlert
                } else {
                    IconName::CircleCheck
                })
                .size(px(14.))
                .flex_none()
                .text_color(color),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(color)
                    .child(self.mcp_notice.clone()),
            )
    }

    fn render_mcp_service(
        &mut self,
        status: &crate::mcp::McpStatus,
        cx: &mut Context<Self>,
    ) -> Div {
        let running = status.running;
        let status_text = if running {
            t!("settings.mcp_status_running").to_string()
        } else {
            t!("settings.mcp_status_stopped").to_string()
        };
        let status_color = if running {
            ds::SUCCESS()
        } else {
            ds::TEXT_FAINT()
        };
        let url = status.url.clone();
        let last_error = status.last_error.clone();

        settings_card()
            .child(mcp_card_title(
                IconName::Server,
                t!("settings.mcp_service_title").to_string(),
            ))
            .child(
                Switch::new("mcp-enabled-switch")
                    .small()
                    .checked(self.mcp.enabled)
                    .label(t!("settings.mcp_enable").to_string())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.mcp_toggle_enabled(*checked, cx);
                    })),
            )
            .child(field_label(t!("settings.mcp_port").to_string()))
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(120.)).child(Input::new(&self.mcp_port_input)))
                    .child(
                        Button::new("mcp-apply-port")
                            .small()
                            .secondary()
                            .outline()
                            .label(t!("settings.mcp_apply_port").to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.mcp_apply_port(cx);
                            })),
                    )
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .child(div().w(px(8.)).h(px(8.)).rounded_full().bg(status_color))
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(status_color)
                                    .child(status_text),
                            ),
                    ),
            )
            .when(url.is_some(), |card| {
                let url = url.clone().unwrap_or_default();
                card.child(field_label(t!("settings.mcp_url_label").to_string()))
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px_2()
                                    .py_1()
                                    .rounded(ds::R_CHIP)
                                    .bg(ds::SURFACE_RAISED())
                                    .text_xs()
                                    .text_color(ds::TEXT())
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(url.clone()),
                            )
                            .child(Clipboard::new("mcp-url-copy").value(url)),
                    )
            })
            .when(last_error.is_some(), |card| {
                card.child(
                    div()
                        .px_2()
                        .py_1()
                        .rounded(ds::R_CHIP)
                        .bg(ds::SURFACE_RAISED())
                        .text_xs()
                        .text_color(ds::DANGER())
                        .child(last_error.unwrap_or_default()),
                )
            })
            .when(running, |card| {
                card.child(
                    div().h_flex().justify_end().child(
                        Button::new("mcp-kill-switch")
                            .small()
                            .danger()
                            .label(t!("settings.mcp_stop").to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.mcp_toggle_enabled(false, cx);
                            })),
                    ),
                )
            })
            .child(
                div()
                    .px_1()
                    .text_xs()
                    .text_color(ds::TEXT_FAINT())
                    .child(t!("settings.mcp_service_hint").to_string()),
            )
    }

    /// “接入 JSON”卡当前视图：(客户端 id, 名称, 是否含本次明文 token, JSON 文本)。
    fn mcp_connect_view(&self) -> (String, String, bool, String) {
        let port = self.mcp.port;
        let selected_id = self
            .mcp_config_client
            .as_deref()
            .filter(|id| self.mcp.clients.iter().any(|c| &c.id == id))
            .map(str::to_string)
            .or_else(|| self.mcp_revealed.as_ref().map(|(id, _)| id.clone()))
            .or_else(|| self.mcp.clients.first().map(|c| c.id.clone()))
            .unwrap_or_default();
        let selected_name = self
            .mcp
            .clients
            .iter()
            .find(|c| c.id == selected_id)
            .map(|c| c.name.clone())
            .unwrap_or_default();
        let revealed_token = self
            .mcp_revealed
            .as_ref()
            .filter(|(id, _)| id == &selected_id)
            .map(|(_, token)| token.clone());
        let has_real_token = revealed_token.is_some();
        let json = mcp_connect_json(
            port,
            revealed_token.as_deref().unwrap_or("<PASTE_CLIENT_TOKEN>"),
        );
        (selected_id, selected_name, has_real_token, json)
    }

    /// 可复制的接入配置卡：选择客户端身份 → 预览 mcpServers JSON → 一键复制。
    fn render_mcp_connect(&mut self, cx: &mut Context<Self>) -> Div {
        let (selected_id, selected_name, token_real, json) = self.mcp_connect_view();
        let clients = self.mcp.clients.clone();
        let has_clients = !clients.is_empty();

        settings_card()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(mcp_card_title(
                        IconName::FileText,
                        t!("settings.mcp_connect_title").to_string(),
                    ))
                    .child(
                        Clipboard::new("mcp-connect-json-copy")
                            .small()
                            .label(t!("settings.mcp_connect_copy").to_string())
                            .tooltip(t!("settings.mcp_connect_copy").to_string())
                            .value(json.clone()),
                    ),
            )
            .child(
                div()
                    .px_1()
                    .text_xs()
                    .text_color(ds::TEXT_FAINT())
                    .child(t!("settings.mcp_connect_hint").to_string()),
            )
            .when(has_clients, |card| {
                card.child(
                    div()
                        .v_flex()
                        .gap_1()
                        .child(field_label(t!("settings.mcp_connect_identity").to_string()))
                        .child(div().h_flex().flex_wrap().items_center().gap_2().children(
                            clients.into_iter().map(|client| {
                                let id = client.id.clone();
                                let active = id == selected_id;
                                Button::new(format!("mcp-connect-pick-{id}"))
                                    .small()
                                    .when(active, |b| b.primary())
                                    .when(!active, |b| b.secondary().outline())
                                    .label(client.name.clone())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.mcp_config_client = Some(id.clone());
                                        cx.notify();
                                    }))
                            }),
                        )),
                )
            })
            .child(
                div()
                    .id("mcp-connect-json-scroll")
                    .w_full()
                    .min_w_0()
                    .p_3()
                    .rounded(ds::R_CHIP)
                    .bg(ds::SURFACE_RAISED())
                    .border_1()
                    .border_color(ds::HAIRLINE())
                    .font_family("Consolas")
                    .text_xs()
                    .text_color(ds::TEXT())
                    .whitespace_nowrap()
                    .overflow_x_scroll()
                    .child(json),
            )
            .child(
                div()
                    .px_1()
                    .text_xs()
                    .text_color(if token_real {
                        ds::SUCCESS()
                    } else {
                        ds::TEXT_FAINT()
                    })
                    .child(if !has_clients {
                        t!("settings.mcp_connect_no_client").to_string()
                    } else if token_real {
                        t!("settings.mcp_connect_token_ready", name = selected_name).to_string()
                    } else {
                        t!(
                            "settings.mcp_connect_token_placeholder",
                            name = selected_name
                        )
                        .to_string()
                    }),
            )
    }

    fn render_mcp_clients(&mut self, cx: &mut Context<Self>) -> Div {
        let clients = self.mcp.clients.clone();
        let revealed_id = self.mcp_revealed.as_ref().map(|(id, _)| id.clone());

        let list = div()
            .v_flex()
            .gap_2()
            .children(clients.into_iter().map(|client| {
                let id = client.id.clone();
                let name = client.name.clone();
                let enabled = client.enabled;
                let is_full = client.role == McpClientRole::Full;
                let is_readonly = client.role == McpClientRole::Readonly;
                let revealed_token = if revealed_id.as_deref() == Some(id.as_str()) {
                    self.mcp_revealed.as_ref().map(|(_, token)| token.clone())
                } else {
                    None
                };

                div()
                    .v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(ds::R_CHIP)
                    .border_1()
                    .border_color(ds::HAIRLINE())
                    .bg(ds::SURFACE())
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .child(
                                        div()
                                            .h_flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .text_size(px(13.))
                                                    .font_semibold()
                                                    .text_color(ds::TEXT_STRONG())
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .text_ellipsis()
                                                    .child(name),
                                            )
                                            .when(!enabled, |row| {
                                                row.child(
                                                    div()
                                                        .flex_none()
                                                        .px_2()
                                                        .py(px(1.))
                                                        .rounded(ds::R_CHIP)
                                                        .bg(ds::SURFACE_RAISED())
                                                        .text_xs()
                                                        .text_color(ds::TEXT_FAINT())
                                                        .child(
                                                            t!("settings.mcp_disabled").to_string(),
                                                        ),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(ds::TEXT_FAINT())
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .child(format!(
                                                "{}: {}",
                                                t!("settings.mcp_id_label"),
                                                id
                                            )),
                                    ),
                            )
                            .child(
                                Button::new(format!("mcp-role-full-{id}"))
                                    .small()
                                    .when(is_full, |b| b.primary())
                                    .when(!is_full, |b| b.ghost())
                                    .label(t!("settings.mcp_role_full").to_string())
                                    .on_click(cx.listener({
                                        let id = id.clone();
                                        move |this, _, _, cx| {
                                            this.mcp_set_role(&id, McpClientRole::Full, cx)
                                        }
                                    })),
                            )
                            .child(
                                Button::new(format!("mcp-role-readonly-{id}"))
                                    .small()
                                    .when(is_readonly, |b| b.primary())
                                    .when(!is_readonly, |b| b.ghost())
                                    .label(t!("settings.mcp_role_readonly").to_string())
                                    .on_click(cx.listener({
                                        let id = id.clone();
                                        move |this, _, _, cx| {
                                            this.mcp_set_role(&id, McpClientRole::Readonly, cx)
                                        }
                                    })),
                            )
                            .child(
                                Switch::new(format!("mcp-client-switch-{id}"))
                                    .small()
                                    .checked(enabled)
                                    .on_click(cx.listener({
                                        let id = id.clone();
                                        move |this, checked: &bool, _, cx| {
                                            if *checked != enabled {
                                                this.mcp_toggle_client(&id, cx);
                                            }
                                        }
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new(format!("mcp-reset-token-{id}"))
                                    .small()
                                    .ghost()
                                    .label(t!("settings.mcp_reset_token").to_string())
                                    .on_click(cx.listener({
                                        let id = id.clone();
                                        move |this, _, _, cx| {
                                            this.mcp_reset_token(&id, cx);
                                        }
                                    })),
                            )
                            .child(
                                Button::new(format!("mcp-delete-client-{id}"))
                                    .small()
                                    .danger()
                                    .label(t!("settings.mcp_delete").to_string())
                                    .on_click(cx.listener({
                                        let id = id.clone();
                                        move |this, _, _, cx| {
                                            this.mcp_delete_client(&id, cx);
                                        }
                                    })),
                            ),
                    )
                    .when(revealed_token.is_some(), |card| {
                        let token = revealed_token.unwrap_or_default();
                        let connect_json = mcp_connect_json(self.mcp.port, &token);
                        card.child(
                            div()
                                .v_flex()
                                .gap_2()
                                .p_2()
                                .rounded(ds::R_CHIP)
                                .bg(ds::SURFACE_RAISED())
                                .border_1()
                                .border_color(ds::HAIRLINE())
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(ds::BRAND_HOVER())
                                        .child(t!("settings.mcp_token_revealed").to_string()),
                                )
                                .child(
                                    div()
                                        .h_flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_xs()
                                                .text_color(ds::TEXT())
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .child(token.clone()),
                                        )
                                        .child(
                                            Clipboard::new(format!("mcp-token-copy-{id}"))
                                                .value(token),
                                        ),
                                )
                                .child(
                                    div().h_flex().justify_end().child(
                                        Clipboard::new(format!("mcp-config-json-copy-{id}"))
                                            .small()
                                            .label(t!("settings.mcp_copy_config_json").to_string())
                                            .tooltip(
                                                t!("settings.mcp_copy_config_json").to_string(),
                                            )
                                            .value(connect_json),
                                    ),
                                ),
                        )
                    })
            }));

        settings_card()
            .child(mcp_card_title(
                IconName::KeyRound,
                t!("settings.mcp_clients_title").to_string(),
            ))
            .child(
                div()
                    .px_1()
                    .text_xs()
                    .text_color(ds::TEXT_FAINT())
                    .child(t!("settings.mcp_clients_hint").to_string()),
            )
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.mcp_new_name_input)),
                    )
                    .child(
                        Button::new("mcp-add-client")
                            .small()
                            .primary()
                            .label(t!("settings.mcp_add_client").to_string())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.mcp_add_client(window, cx);
                            })),
                    ),
            )
            .child(list)
    }

    fn render_mcp_policy(&mut self, cx: &mut Context<Self>) -> Div {
        let roots = self.mcp.allowed_roots.clone();

        let roots_list = div()
            .v_flex()
            .gap_2()
            .children(roots.into_iter().map(|root| {
                let root_for_remove = root.clone();
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(ds::R_CHIP)
                    .bg(ds::SURFACE())
                    .border_1()
                    .border_color(ds::HAIRLINE())
                    .child(
                        Icon::new(IconName::FolderOpen)
                            .size(px(14.))
                            .flex_none()
                            .text_color(ds::TEXT_FAINT()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(ds::TEXT())
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(root),
                    )
                    .child(
                        Button::new(format!("mcp-remove-root-{root_for_remove}"))
                            .small()
                            .ghost()
                            .label(t!("settings.mcp_remove").to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.mcp_remove_root(&root_for_remove, cx);
                            })),
                    )
            }));

        settings_card()
            .child(mcp_card_title(
                IconName::ShieldCheck,
                t!("settings.mcp_policy_title").to_string(),
            ))
            .child(field_label(t!("settings.mcp_peers").to_string()))
            .child(Input::new(&self.mcp_peers_input))
            .child(
                div().h_flex().justify_end().child(
                    Button::new("mcp-apply-peers")
                        .small()
                        .secondary()
                        .outline()
                        .label(t!("settings.mcp_apply_peers").to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.mcp_apply_peers(cx);
                        })),
                ),
            )
            .child(field_label(t!("settings.mcp_roots").to_string()))
            .child(roots_list)
            .child(
                div().h_flex().justify_start().child(
                    Button::new("mcp-add-root")
                        .small()
                        .secondary()
                        .outline()
                        .label(t!("settings.mcp_add_folder").to_string())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.mcp_pick_root(window, cx);
                        })),
                ),
            )
            .child(
                div()
                    .px_1()
                    .text_xs()
                    .text_color(ds::TEXT_FAINT())
                    .child(t!("settings.mcp_roots_hint").to_string()),
            )
            .child(field_label(t!("settings.mcp_rates").to_string()))
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .items_end()
                    .gap_3()
                    .child(
                        div()
                            .v_flex()
                            .gap_1()
                            .w(px(110.))
                            .child(field_label(t!("settings.mcp_rate_read").to_string()))
                            .child(Input::new(&self.mcp_rate_read_input)),
                    )
                    .child(
                        div()
                            .v_flex()
                            .gap_1()
                            .w(px(110.))
                            .child(field_label(t!("settings.mcp_rate_write").to_string()))
                            .child(Input::new(&self.mcp_rate_write_input)),
                    )
                    .child(
                        div()
                            .v_flex()
                            .gap_1()
                            .w(px(130.))
                            .child(field_label(t!("settings.mcp_max_file_mb").to_string()))
                            .child(Input::new(&self.mcp_max_mb_input)),
                    )
                    .child(
                        Button::new("mcp-apply-limits")
                            .small()
                            .secondary()
                            .outline()
                            .label(t!("settings.mcp_apply_limits").to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.mcp_apply_limits(cx);
                            })),
                    ),
            )
    }

    fn render_mcp_audit(&mut self, audit_path: &str, cx: &mut Context<Self>) -> Div {
        settings_card()
            .child(mcp_card_title(
                IconName::ScrollText,
                t!("settings.mcp_audit_title").to_string(),
            ))
            .child(
                div()
                    .px_1()
                    .text_xs()
                    .text_color(ds::TEXT_FAINT())
                    .child(t!("settings.mcp_audit_hint").to_string()),
            )
            .child(field_label(t!("settings.mcp_audit_path").to_string()))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .py_1()
                            .rounded(ds::R_CHIP)
                            .bg(ds::SURFACE())
                            .border_1()
                            .border_color(ds::HAIRLINE())
                            .text_xs()
                            .text_color(ds::TEXT_MUTED())
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(audit_path.to_string()),
                    )
                    .child(Clipboard::new("mcp-audit-path-copy").value(audit_path.to_string())),
            )
            .child(
                div().h_flex().justify_end().child(
                    Button::new("mcp-open-audit")
                        .small()
                        .secondary()
                        .outline()
                        .label(t!("settings.mcp_open_audit").to_string())
                        .on_click(cx.listener(|this, _, _, _cx| {
                            this.mcp_open_audit();
                        })),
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
    let mut options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, settings_size, cx)),
        // 与 gpui-component TitleBar 配套：无边框自绘标题栏 + 自有拖拽。
        ..TitleBar::window_options()
    };
    // 与窗口内自绘标题栏一致的原生标题，供任务栏 / Alt+Tab 显示。
    if let Some(titlebar) = options.titlebar.as_mut() {
        titlebar.title =
            Some(format!("{} - {}", t!("settings.title"), t!("app.brand")).into());
    }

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
            this.text_color(ds::ON_RAIL())
                .hover(|this| this.bg(ds::ROW_HOVER()).text_color(ds::TEXT_STRONG()))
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
    pub(super) fn render_title_trailing(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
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
