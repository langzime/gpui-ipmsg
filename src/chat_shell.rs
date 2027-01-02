use crate::app_state::{self, AppState};
use crate::config::{self, CloseBehavior, ThemeMode};
use crate::logic;
use crate::tray;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Icon, Sizable, StyledExt, TitleBar,
    button::{Button, ButtonVariants},
    input::{InputEvent, InputState, TextareaState},
    resizable::{h_resizable, resizable_panel},
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

/// 应用自有设计系统：在 gpui-component 主题令牌之上，定义统一的品牌色、
/// 中性色阶、头像配色与圆角，让侧边导航、会话列表、聊天区与输入区共享
/// 同一套「静谧靛蓝 + 柔和卡片」视觉语言，避免各处随意取色。
pub(crate) mod design {
    use gpui_kit::{Hsla, Pixels, Rgba, px};

    /// const 构造不透明 RGB（gpui::rgb 不是 const fn，这里自行实现）。
    pub(crate) const fn hex(hex: u32) -> Rgba {
        Rgba {
            r: ((hex >> 16) & 0xFF) as f32 / 255.0,
            g: ((hex >> 8) & 0xFF) as f32 / 255.0,
            b: (hex & 0xFF) as f32 / 255.0,
            a: 1.0,
        }
    }

    /// const 构造带 alpha 的颜色（alpha 0~1）。
    pub(crate) const fn hexa(value: u32, alpha: f32) -> Rgba {
        let mut color = hex(value);
        color.a = alpha;
        color
    }

    #[inline]
    pub(crate) fn c(color: Rgba) -> Hsla {
        color.into()
    }

    // ── 设计令牌：深色 Rusty / 白天浅色双调色板，运行时按主题选择────────
    use std::sync::atomic::{AtomicU8, Ordering};

    /// 一套完整的语义调色板。深色 / 浅色各一份，渲染时由全局当前主题选择。
    #[derive(Clone, Copy)]
    struct Palette {
        brand: Rgba,
        brand_hover: Rgba,
        brand_active: Rgba,
        brand_soft: Rgba,
        brand_soft_strong: Rgba,
        app_bg: Rgba,
        rail_bg: Rgba,
        panel_bg: Rgba,
        card_bg: Rgba,
        chat_bg: Rgba,
        surface: Rgba,
        surface_raised: Rgba,
        row_hover: Rgba,
        popup: Rgba,
        composer_bg: Rgba,
        bubble_own: Rgba,
        bubble_other: Rgba,
        own_meta: Rgba,
        own_read: Rgba,
        text_strong: Rgba,
        text: Rgba,
        text_muted: Rgba,
        text_faint: Rgba,
        on_brand: Rgba,
        on_rail: Rgba,
        on_rail_active: Rgba,
        hairline: Rgba,
        hairline_strong: Rgba,
        focus_border: Rgba,
        danger: Rgba,
        danger_light: Rgba,
        success: Rgba,
        // 自己（暖橙）气泡内的内嵌文件卡片：叠层 / 描边 / 图标托底。
        bubble_overlay: Rgba,
        bubble_overlay_border: Rgba,
        bubble_icon_bg: Rgba,
        selection: Rgba,
        scrollbar_thumb_hover: Rgba,
        success_fg: Rgba,
    }

    /// Rusty Teams 深色板（对齐 rusty-teams ui-kit 的 rusty 配色）。
    const DARK: Palette = Palette {
        brand: hex(0xCE6A3B),        // accent
        brand_hover: hex(0xE08A5C),  // accent_text
        brand_active: hex(0xA84F27), // accent_strong
        brand_soft: hex(0x3A2A23),   // mention_background
        brand_soft_strong: hex(0x4A352B),
        // 背景层级：background(0F0F10) < surface(161617) < raised(232325)
        app_bg: hex(0x0F0F10),
        rail_bg: hex(0x0F0F10),
        panel_bg: hex(0x0F0F10),
        card_bg: hex(0x161617), // surface
        chat_bg: hex(0x0F0F10),
        surface: hex(0x161617),
        surface_raised: hex(0x232325),
        row_hover: hex(0x1C1C1E),
        popup: hex(0x2C2C2F),
        composer_bg: hex(0x19191B), // reply_surface
        bubble_own: hex(0x4F2A1B),
        bubble_other: hex(0x232325),
        own_meta: hex(0xC9A28C),
        own_read: hex(0xF5C4A5),
        text_strong: hex(0xE4E4E7),
        text: hex(0xD4D4D8),
        text_muted: hex(0xA1A1A6),
        text_faint: hex(0x8E8E93),
        on_brand: hex(0x0F0F10), // 橙底上的深色文字/图标
        on_rail: hex(0xA1A1A6),
        on_rail_active: hex(0xE08A5C),
        hairline: hex(0x262628),        // border
        hairline_strong: hex(0x3F3F42), // border_strong
        focus_border: hexa(0xCE6A3B, 0.55),
        danger: hex(0xF0615A),
        danger_light: hex(0xF2A09A), // 深棕自己气泡上的错误文
        success: hex(0x3FB950),
        bubble_overlay: hexa(0xFFFFFF, 0.07),
        bubble_overlay_border: hexa(0xFFFFFF, 0.12),
        bubble_icon_bg: hexa(0xFFFFFF, 0.12),
        selection: hexa(0xCE6A3B, 0.38),
        scrollbar_thumb_hover: hex(0x525258),
        success_fg: hex(0x0B120C),
    };

    /// 白天浅色板：App/聊天底用浅灰，卡片/气泡用纯白，强调橙加深以保证
    /// 浅底上的文字与控件对比度；层级主要靠底色差 + 细描边 + 阴影表达。
    const LIGHT: Palette = Palette {
        brand: hex(0xC85A2C),
        brand_hover: hex(0xA84A22), // 浅橙软底上的深橙文字 / 按钮 hover 加深
        brand_active: hex(0x8F3E1C),
        brand_soft: hex(0xF7E4D8),
        brand_soft_strong: hex(0xF0D2BE),
        app_bg: hex(0xF3F3F5),
        rail_bg: hex(0xECECF0),
        panel_bg: hex(0xF8F8FA),
        card_bg: hex(0xFFFFFF),
        chat_bg: hex(0xF3F3F5),
        surface: hex(0xFFFFFF),
        surface_raised: hex(0xE9E9EE), // 选中 / 中性交互填充
        row_hover: hex(0xEDEDF1),
        popup: hex(0xFFFFFF),
        composer_bg: hex(0xFFFFFF),
        bubble_own: hex(0xF6DCCB), // 浅橙自己气泡
        bubble_other: hex(0xFFFFFF),
        own_meta: hex(0x9A5A33),
        own_read: hex(0xB04E22),
        text_strong: hex(0x1B1B1F),
        text: hex(0x2A2A30),
        text_muted: hex(0x62626C),
        text_faint: hex(0x8A8A94),
        on_brand: hex(0xFFFFFF), // 加深橙底上的白色文字/图标
        on_rail: hex(0x666670),
        on_rail_active: hex(0xB04E22),
        hairline: hex(0xE3E3E8),
        hairline_strong: hex(0xC7C7D0),
        focus_border: hexa(0xC85A2C, 0.55),
        danger: hex(0xD23B3B),
        danger_light: hex(0xB42318), // 浅橙气泡上的错误文用深红
        success: hex(0x2F8F46),
        bubble_overlay: hexa(0x7A3B16, 0.06),
        bubble_overlay_border: hexa(0x8A4A22, 0.18),
        bubble_icon_bg: hexa(0xB04E22, 0.14),
        selection: hexa(0xC85A2C, 0.25),
        scrollbar_thumb_hover: hex(0xA6A6B0),
        success_fg: hex(0xFFFFFF),
    };

    /// 当前实际生效的是否为浅色板（0=深色，1=浅色）。由主题偏好与系统外观解析后写入。
    static LIGHT_ACTIVE: AtomicU8 = AtomicU8::new(0);

    pub(crate) fn set_light_mode(light: bool) {
        LIGHT_ACTIVE.store(light as u8, Ordering::Relaxed);
    }

    pub(crate) fn is_light_mode() -> bool {
        LIGHT_ACTIVE.load(Ordering::Relaxed) == 1
    }

    // 语义色访问器：调用点保持 `ds::BRAND()` 形式，按当前主题返回深/浅值。
    macro_rules! define_colors {
        ($($name:ident => $field:ident),* $(,)?) => {
            $(
                #[allow(non_snake_case)]
                #[inline]
                pub(crate) fn $name() -> Rgba {
                    if is_light_mode() { LIGHT.$field } else { DARK.$field }
                }
            )*
        };
    }

    define_colors! {
        BRAND => brand,
        BRAND_HOVER => brand_hover,
        BRAND_ACTIVE => brand_active,
        BRAND_SOFT => brand_soft,
        BRAND_SOFT_STRONG => brand_soft_strong,
        APP_BG => app_bg,
        RAIL_BG => rail_bg,
        PANEL_BG => panel_bg,
        CARD_BG => card_bg,
        CHAT_BG => chat_bg,
        SURFACE => surface,
        SURFACE_RAISED => surface_raised,
        ROW_HOVER => row_hover,
        POPUP => popup,
        COMPOSER_BG => composer_bg,
        BUBBLE_OWN => bubble_own,
        BUBBLE_OTHER => bubble_other,
        OWN_META => own_meta,
        OWN_READ => own_read,
        TEXT_STRONG => text_strong,
        TEXT => text,
        TEXT_MUTED => text_muted,
        TEXT_FAINT => text_faint,
        ON_BRAND => on_brand,
        ON_RAIL => on_rail,
        ON_RAIL_ACTIVE => on_rail_active,
        HAIRLINE => hairline,
        HAIRLINE_STRONG => hairline_strong,
        FOCUS_BORDER => focus_border,
        DANGER => danger,
        DANGER_LIGHT => danger_light,
        SUCCESS => success,
        BUBBLE_OVERLAY => bubble_overlay,
        BUBBLE_OVERLAY_BORDER => bubble_overlay_border,
        BUBBLE_ICON_BG => bubble_icon_bg,
        SELECTION => selection,
        SCROLLBAR_THUMB_HOVER => scrollbar_thumb_hover,
        SUCCESS_FG => success_fg,
    }

    pub(crate) const R_CARD: Pixels = px(10.);
    pub(crate) const R_BUBBLE: Pixels = px(10.);
    pub(crate) const R_CHIP: Pixels = px(8.);

    /// 由名字稳定生成头像配色：同一昵称始终映射到同一组中深彩底 + 浅彩字
    /// （深色主题专用，对齐 rusty-teams 的 AVATAR_PALETTE）。
    const AVATAR_PALETTES: [(u32, u32); 8] = [
        (0x9A4A22, 0xF3C19B),
        (0x44606E, 0xB6D4E2),
        (0x8A3434, 0xF2B4B4),
        (0x4F6A3C, 0xC4E2A6),
        (0x6A4F7A, 0xD6C0EC),
        (0x2F6B63, 0xA6E2D6),
        (0x3B4F8A, 0xB7C6F2),
        (0x7A3F5C, 0xF0BFD6),
    ];

    pub(crate) fn avatar_palette(seed: &str) -> (Hsla, Hsla) {
        // FNV-1a 64 位哈希，保证映射稳定且零依赖。
        let mut h: u64 = 0xcbf29ce484222325;
        for b in seed.bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        let (bg, fg) = AVATAR_PALETTES[(h as usize) % AVATAR_PALETTES.len()];
        (c(hex(bg)), c(hex(fg)))
    }

    pub(crate) fn initial_of(name: &str) -> String {
        let name = name.trim();
        // 局域网未设置昵称时，对端名就是 IP(:端口)（如 192.168.1.8:2425）。
        // 取 IPv4 最后一段主机号作为头像字符，避免同网段设备头像全是同一个 "1"。
        let host = name.rsplit_once(':').map_or(name, |(h, _)| h);
        let octets: Vec<&str> = host.split('.').collect();
        if octets.len() == 4
            && octets
                .iter()
                .all(|part| !part.is_empty() && part.parse::<u8>().is_ok())
        {
            return octets[3].to_string();
        }
        name.chars()
            .next()
            .map(|ch| ch.to_uppercase().to_string())
            .unwrap_or_else(|| "?".to_string())
    }
}

/// 注入 Rusty Teams 深色主题：直接覆盖 gpui-component 的颜色令牌（不改 mode，
/// 避免主题切换流程用预设色反向覆盖），让 Input / Button / TitleBar / 滚动条
/// 等内置控件与手写面板共用同一套深色令牌。
pub(crate) fn apply_theme(cx: &mut App) {
    gpui_kit::component::theme::Theme::update(cx, |t| {
        // rusty-teams：radius_lg = 10，整体偏紧凑。
        t.radius = px(8.);
        t.radius_lg = px(10.);
        t.window_radius = px(8.);
        t.shadow = true;
        t.focus_ring = true;

        // 强调橙；橙底上使用近黑文字（on_accent = #0F0F10）。
        t.primary = design::c(design::BRAND());
        t.primary_hover = design::c(design::BRAND_HOVER());
        t.primary_active = design::c(design::BRAND_ACTIVE());
        t.primary_foreground = design::c(design::ON_BRAND());
        // GPUI Kit 1.1 的 Button::primary 取独立的 button_primary 令牌。
        t.button_primary = design::c(design::BRAND());
        t.button_primary_hover = design::c(design::BRAND_HOVER());
        t.button_primary_active = design::c(design::BRAND_ACTIVE());
        t.button_primary_foreground = design::c(design::ON_BRAND());

        t.background = design::c(design::APP_BG());
        t.foreground = design::c(design::TEXT());

        t.popover = design::c(design::POPUP());
        t.popover_foreground = design::c(design::TEXT_STRONG());

        t.secondary = design::c(design::SURFACE_RAISED());
        t.secondary_hover = design::c(design::POPUP());
        t.secondary_active = design::c(design::HAIRLINE_STRONG());
        t.secondary_foreground = design::c(design::TEXT_STRONG());

        t.muted = design::c(design::SURFACE());
        t.muted_foreground = design::c(design::TEXT_MUTED());
        t.accent = design::c(design::BRAND_SOFT());
        t.accent_foreground = design::c(design::BRAND_HOVER());

        t.border = design::c(design::HAIRLINE());
        t.input = design::c(design::HAIRLINE_STRONG());
        t.ring = design::c(design::BRAND());

        t.danger = design::c(design::DANGER());
        t.danger_foreground = design::c(design::hex(0xFFFFFF));
        t.success = design::c(design::SUCCESS());
        t.success_foreground = design::c(design::SUCCESS_FG());

        t.sidebar = design::c(design::APP_BG());
        t.sidebar_foreground = design::c(design::TEXT());
        t.sidebar_border = design::c(design::HAIRLINE());
        t.sidebar_accent = design::c(design::BRAND_SOFT());
        t.sidebar_accent_foreground = design::c(design::BRAND_HOVER());
        t.sidebar_primary = design::c(design::BRAND());
        t.sidebar_primary_foreground = design::c(design::ON_BRAND());

        t.list_hover = design::c(design::ROW_HOVER());
        t.list_active = design::c(design::SURFACE_RAISED());
        t.list_active_border = gpui_kit::transparent_black();

        // rusty-teams 标题栏与窗口同底色、无分割线。
        t.title_bar = design::c(design::APP_BG());
        t.title_bar_border = gpui_kit::transparent_black();

        t.scrollbar = gpui_kit::transparent_black();
        t.scrollbar_thumb = design::c(design::HAIRLINE_STRONG());
        t.scrollbar_thumb_hover = design::c(design::SCROLLBAR_THUMB_HOVER());

        t.caret = design::c(design::BRAND_HOVER());
        t.selection = design::c(design::SELECTION());
    });
}

/// 系统当前是否为浅色外观（VibrantLight 也算浅色）。
pub(crate) fn system_appearance_is_light(appearance: WindowAppearance) -> bool {
    matches!(
        appearance,
        WindowAppearance::Light | WindowAppearance::VibrantLight
    )
}

/// 按用户偏好与系统外观解析最终是否使用浅色主题。
pub(crate) fn resolve_light_mode(mode: ThemeMode, system_light: bool) -> bool {
    match mode {
        ThemeMode::Light => true,
        ThemeMode::Dark => false,
        ThemeMode::System => system_light,
    }
}

/// 依据配置偏好 + 窗口系统外观，切换整套主题（设计令牌开关 + gpui-component 全局主题）。
///
/// 启动早期（尚无窗口）可传 `None`，退回 `App::window_appearance()`。
pub(crate) fn apply_theme_mode(mode: ThemeMode, window: Option<&Window>, cx: &mut App) {
    let system_light = match window {
        Some(window) => system_appearance_is_light(window.appearance()),
        None => system_appearance_is_light(cx.window_appearance()),
    };
    design::set_light_mode(resolve_light_mode(mode, system_light));
    apply_theme(cx);
}

/// 让平台原生窗口标题（任务栏按钮、Alt+Tab、任务管理器、辅助功能）跟随当前
/// 界面语言。仅在标题实际变化时调用 `set_window_title`，避免每次渲染重复设置。
pub(crate) fn sync_native_title(window: &mut Window, title: &str) {
    if window.window_title() != title {
        window.set_window_title(title);
    }
}

/// 主窗口一体化标题栏（rusty-teams 规格：48px、近黑底、无分割线）：
/// 左侧为品牌标识/名称/版本胶囊；调用方可继续 `.child()` 追加右侧元素
/// （本人头像），gpui-component 内置 Windows 窗口控制按钮始终在最右。
/// 拖拽移动、双击最大化与原生边缘缩放均由 TitleBar/平台层处理。
pub(crate) fn chrome_title_bar() -> TitleBar {
    TitleBar::new()
        .h(px(48.))
        .bg(design::c(design::APP_BG()))
        .border_b_1()
        .border_color(gpui_kit::transparent_black())
        .child(
            div()
                .h_flex()
                .h_full()
                .items_center()
                .gap_2()
                .pl(px(2.))
                .child(
                    div()
                        .size(px(26.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(7.))
                        .bg(design::c(design::BRAND()))
                        .child(
                            Icon::new(IconName::MessagesSquare)
                                .size(px(15.))
                                .text_color(design::c(design::ON_BRAND())),
                        ),
                )
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_semibold()
                        .text_color(design::c(design::TEXT_STRONG()))
                        .child(t!("app.brand").to_string()),
                )
                .child(
                    div()
                        .ml(px(2.))
                        .h(px(18.))
                        .px(px(7.))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .bg(design::c(design::hexa(0xCE6A3B, 0.16)))
                        .text_size(px(10.5))
                        .font_semibold()
                        .text_color(design::c(design::BRAND_HOVER()))
                        .child(format!("v{}", env!("CARGO_PKG_VERSION"))),
                ),
        )
}

/// 二级窗口（设置）的标题栏：与主标题栏同高、同底色，
/// 左侧为橙色软底图标 + 窗口标题，右侧同样是内置窗口控制按钮。
pub(crate) fn secondary_chrome_title_bar(title: String, icon: IconName) -> TitleBar {
    TitleBar::new()
        .h(px(48.))
        .bg(design::c(design::APP_BG()))
        .border_b_1()
        .border_color(gpui_kit::transparent_black())
        .child(
            div()
                .h_flex()
                .h_full()
                .items_center()
                .gap_2p5()
                .pl(px(2.))
                .child(
                    div()
                        .size(px(26.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(7.))
                        .bg(design::c(design::BRAND_SOFT()))
                        .child(
                            Icon::new(icon)
                                .size(px(15.))
                                .text_color(design::c(design::BRAND_HOVER())),
                        ),
                )
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_semibold()
                        .text_color(design::c(design::TEXT_STRONG()))
                        .child(title),
                ),
        )
}

#[derive(Clone)]
pub(crate) struct Conversation {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) subtitle: String,
    /// 最后一条消息的 Unix 秒；0 表示尚无消息。列表时间在渲染时按当前
    /// 语言由该值格式化，切换语言无需重建会话列表。
    pub(crate) last_ts: i64,
    pub(crate) unread: u32,
}

/// UI 侧共享状态的 Entity：由状态 actor 的 `StateDelta` 推送驱动更新，
/// 并通过 `EventEmitter<UiEvent>` 通知订阅者。ChatShell 由此只保留选择、
/// 滚动、输入草稿等本地态（docs/architecture.md §4.2：事件推送替代轮询）。
/// 消息直接使用 `app_state::ChatMessage` 领域模型，仅做投影（会话列表项、
/// 展示文本），不再维护第三套消息表示（中期项 2）。
pub(crate) struct UiState {
    conversations: Vec<Conversation>,
    messages_by_conversation: HashMap<String, Vec<app_state::ChatMessage>>,
    unread: HashMap<SocketAddr, u32>,
    users: Vec<app_state::OnlineUser>,
    /// 各会话是否还有未同步的更早历史（上翻经 LoadMore 按需加载）。
    has_more: HashMap<SocketAddr, bool>,
}

#[derive(Debug)]
pub(crate) enum UiEvent {
    /// 新消息进入某会话（订阅方据此决定是否自动滚动到底部）。
    MessageAdded { conv_id: String },
    /// 上翻加载到更早历史；`count` 为实际 prepend 条数，订阅方据此恢复滚动位置。
    MessagesLoaded { conv_id: String, count: usize },
    /// 设置已保存，UI 语言可能已切换。
    SettingsChanged,
    /// 其余数据变化（初始同步、用户列表、传输进度、未读）。
    Changed,
}

impl EventEmitter<UiEvent> for UiState {}

/// 会话归属：以对端地址为稳定 id。
fn peer_addr(message: &app_state::ChatMessage) -> SocketAddr {
    if message.is_me {
        message.to
    } else {
        message.from
    }
}

/// 展示文本投影：领域消息不携带本地化气泡文案时，依据附件类型生成。
pub(crate) fn display_text(message: &app_state::ChatMessage) -> String {
    if !message.text.is_empty() {
        message.text.clone()
    } else if let Some(file) = &message.file {
        if file.is_dir {
            t!("file.folder_prefix", name = file.name.clone()).to_string()
        } else {
            t!("file.file_prefix", name = file.name.clone()).to_string()
        }
    } else {
        String::new()
    }
}

impl UiState {
    /// 由 users + messages + unread 重建会话列表（按名称排序、取每会话
    /// 最后一条消息做预览）。成本 O(#users + #convs)，与消息总量无关。
    fn rebuild_conversations(&mut self) {
        let mut convs = HashMap::<String, Conversation>::new();
        for user in &self.users {
            let id = user.addr.to_string();
            let subtitle = if user.group.is_empty() {
                format!("{} - {}", user.addr, user.host)
            } else {
                format!("{} - {}", user.addr, user.group)
            };
            convs.insert(
                id.clone(),
                Conversation {
                    id,
                    name: user.name.clone(),
                    subtitle,
                    last_ts: 0,
                    unread: 0,
                },
            );
        }
        for (id, msgs) in &self.messages_by_conversation {
            let subtitle = msgs.last().map(display_text).unwrap_or_default();
            let last_ts = msgs.last().map(|m| m.ts).unwrap_or(0);
            match convs.get_mut(id) {
                Some(conv) => {
                    conv.subtitle = subtitle;
                    conv.last_ts = last_ts;
                }
                None => {
                    convs.insert(
                        id.clone(),
                        Conversation {
                            id: id.clone(),
                            name: id.clone(),
                            subtitle,
                            last_ts,
                            unread: 0,
                        },
                    );
                }
            }
        }
        for conv in convs.values_mut() {
            if let Ok(addr) = conv.id.parse::<SocketAddr>() {
                conv.unread = self.unread.get(&addr).copied().unwrap_or(0);
            }
        }
        let mut list: Vec<Conversation> = convs.into_values().collect();
        // 最近有消息的会话置顶；无消息（last_ts=0）的在线联系人按名称排在后面。
        // 同时间戳（如同批导入的旧记录）再以名称定序，保证顺序稳定。
        list.sort_by(|a, b| b.last_ts.cmp(&a.last_ts).then_with(|| a.name.cmp(&b.name)));
        self.conversations = list;
    }

    fn apply(&mut self, delta: app_state::StateDelta, cx: &mut Context<Self>) {
        match delta {
            app_state::StateDelta::Sync { messages, has_more } => {
                let mut grouped = HashMap::<String, Vec<app_state::ChatMessage>>::new();
                for message in &messages {
                    grouped
                        .entry(peer_addr(message).to_string())
                        .or_default()
                        .push(message.clone());
                }
                self.messages_by_conversation = grouped;
                self.has_more = has_more;
                self.rebuild_conversations();
                cx.emit(UiEvent::Changed);
            }
            app_state::StateDelta::UsersChanged { users } => {
                self.users = users;
                self.rebuild_conversations();
                cx.emit(UiEvent::Changed);
            }
            app_state::StateDelta::MessageAdded { message } => {
                let conv_id = peer_addr(&message).to_string();
                self.messages_by_conversation
                    .entry(conv_id.clone())
                    .or_default()
                    .push(message);
                self.rebuild_conversations();
                cx.emit(UiEvent::MessageAdded { conv_id });
            }
            app_state::StateDelta::MessageUpdated { message } => {
                let conv_id = peer_addr(&message).to_string();
                let hit = if let Some(list) = self.messages_by_conversation.get_mut(&conv_id)
                    && let Some(pos) = list.iter().position(|m| m.id == message.id)
                {
                    list[pos] = message.clone();
                    true
                } else {
                    false
                };
                log::info!(
                    "ui: MessageUpdated id={} conv={} hit={} file_error={} sending={}",
                    message.id,
                    conv_id,
                    hit,
                    message.file.as_ref().map(|f| f.error).unwrap_or(false),
                    message.file.as_ref().map(|f| f.sending).unwrap_or(false),
                );
                cx.emit(UiEvent::Changed);
            }
            app_state::StateDelta::MessagesLoaded {
                addr,
                messages,
                has_more,
            } => {
                // 批量更早历史 prepend 到会话头部。按 id 去重：极端情况下同一
                // 游标可能被重复派发（会话切换等竞态），避免重复插入。
                let id = addr.to_string();
                self.has_more.insert(addr, has_more);
                let list = self.messages_by_conversation.entry(id.clone()).or_default();
                let mut older = messages;
                let existing: std::collections::HashSet<u64> = list.iter().map(|m| m.id).collect();
                older.retain(|m| !existing.contains(&m.id));
                let count = older.len();
                older.append(list);
                *list = older;
                cx.emit(UiEvent::MessagesLoaded { conv_id: id, count });
            }
            app_state::StateDelta::UnreadChanged { addr, unread } => {
                self.unread.insert(addr, unread);
                let id = addr.to_string();
                if let Some(conv) = self.conversations.iter_mut().find(|c| c.id == id) {
                    conv.unread = unread;
                }
                cx.emit(UiEvent::Changed);
            }
            app_state::StateDelta::SettingsChanged => {
                cx.emit(UiEvent::SettingsChanged);
            }
        }
    }

    pub(crate) fn conversations(&self) -> &[Conversation] {
        &self.conversations
    }

    pub(crate) fn conversation(&self, id: &str) -> Option<&Conversation> {
        self.conversations.iter().find(|c| c.id == id)
    }

    pub(crate) fn messages_for(&self, conv_id: &str) -> &[app_state::ChatMessage] {
        self.messages_by_conversation
            .get(conv_id)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    /// 上翻判定输入：该会话是否还有更早历史（has_more），以及当前最旧消息的
    /// id（作为 LoadMore 的 `before_id` 游标）。
    pub(crate) fn oldest_id_and_has_more(&self, conv_id: &str) -> (bool, Option<u64>) {
        let has_more = self
            .messages_by_conversation
            .get(conv_id)
            .and_then(|_| {
                let addr = conv_id.parse::<SocketAddr>().ok()?;
                self.has_more.get(&addr).copied()
            })
            .unwrap_or(false);
        let oldest = self
            .messages_by_conversation
            .get(conv_id)
            .and_then(|msgs| msgs.first().map(|m| m.id));
        (has_more, oldest)
    }
}

pub(crate) struct ChatShell {
    pub(crate) ui_state: Entity<UiState>,
    pub(crate) search_input: Entity<InputState>,
    pub(crate) compose_input: Entity<TextareaState>,
    pub(crate) message_scroll_handle: ScrollHandle,
    pub(crate) conversation_scroll_handle: ScrollHandle,
    /// 选中会话的稳定 id（SocketAddr 字符串）。选择是 UI 本地态。
    pub(crate) selected_id: Option<String>,
    pub(crate) search_text: String,
    pub(crate) compose_text: String,
    /// 搜索框 / 消息编辑器是否持有焦点（驱动外层卡片的焦点描边）。
    pub(crate) search_focused: bool,
    pub(crate) compose_focused: bool,
    /// OS 文件拖拽是否正悬停在窗口上（驱动全屏拖放遮罩）。
    pub(crate) file_drag_over: bool,
    /// 本次拖拽顶层路径中普通文件 / 文件夹的数量，用于遮罩提示。
    pub(crate) file_drag_files: usize,
    pub(crate) file_drag_dirs: usize,
    pub(crate) app_state: Arc<AppState>,
    pending_scroll_to_bottom_frames: u8,
    stick_to_bottom: bool,
    /// 上翻加载更早历史：节流标记（防重复派发）与滚动锚点（prepend 后恢复
    /// 视口位置，记录的是派发时顶部可见行的子元素索引）。
    loading_more: bool,
    load_more_anchor: Option<usize>,
    /// 关闭确认弹窗是否打开（CloseBehavior::Ask 时点 X 触发）。
    close_dialog_open: bool,
    /// 弹窗中“不再询问”勾选状态。
    close_remember: bool,
    /// 已确认退出：关闭守卫放行（弹窗“直接退出”/托盘菜单退出置位）。
    quitting: bool,
    /// 已同步到托盘图标的总未读数，仅在变化时重建图标。
    tray_unread_synced: u32,
    _subscriptions: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl ChatShell {
    fn update_localized_placeholders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input.update(cx, |input, cx| {
            input.set_placeholder(t!("chat.search_placeholder").to_string(), window, cx);
        });
        self.compose_input.update(cx, |input, cx| {
            input.set_placeholder(t!("composer.placeholder").to_string(), window, cx);
        });
    }

    fn clear_selected_unread_if_needed(&mut self, cx: &mut Context<Self>) {
        if !self.stick_to_bottom {
            return;
        }
        let Some(selected_id) = self.selected_id.clone() else {
            return;
        };
        let cleared = self.ui_state.update(cx, |state, _| {
            state
                .conversations
                .iter_mut()
                .find(|c| c.id == selected_id)
                .map(|conv| std::mem::replace(&mut conv.unread, 0) > 0)
                .unwrap_or(false)
        });
        if cleared && let Ok(addr) = selected_id.parse::<SocketAddr>() {
            self.app_state
                .dispatch(app_state::StateCmd::ClearUnread { addr });
        }
        // 本地未读已立即清零，不必等待 actor 回推 UnreadChanged。
        self.sync_tray_badge(cx);
    }

    /// 以 UiState 中各会话未读之和刷新托盘角标；仅在总数变化时重建托盘图标，
    /// 避免每次 render/事件都调用 Shell_NotifyIcon。
    fn sync_tray_badge(&mut self, cx: &mut Context<Self>) {
        let total: u32 = self
            .ui_state
            .read(cx)
            .conversations()
            .iter()
            .map(|conv| conv.unread)
            .sum();
        if total != self.tray_unread_synced {
            self.tray_unread_synced = total;
            tray::set_unread(total);
        }
    }

    fn is_message_scroll_near_bottom(&self) -> bool {
        // In this scroll model, current offset is negative and max_offset is positive.
        // Near bottom means their sum is near zero (e.g. -6296 + 6296 ~= 0).
        let current = self.message_scroll_handle.offset().y;
        let bottom = self.message_scroll_handle.max_offset().y;
        (current + bottom).abs() <= px(80.)
    }

    /// 上翻接近顶部且该会话还有更早历史时，按需加载一批（LoadMore）。
    /// 与 `stick_to_bottom` 同模式在 render 里检测；`loading_more` 节流保证
    /// 同一时刻最多一个在途请求。内容不足一屏时 offset 恒为 0，也会命中此
    /// 分支——这正好让短会话自动加载完整个历史。
    fn maybe_load_more_history(&mut self, cx: &mut Context<Self>) {
        if self.loading_more {
            return;
        }
        // offset <= 0，接近顶部即接近 0。
        if self.message_scroll_handle.offset().y >= px(-24.) {
            let Some(selected_id) = self.selected_id.clone() else {
                return;
            };
            let Ok(addr) = selected_id.parse::<SocketAddr>() else {
                return;
            };
            let (has_more, oldest) = self.ui_state.read(cx).oldest_id_and_has_more(&selected_id);
            let Some(before_id) = oldest else {
                return;
            };
            if !has_more {
                return;
            }
            self.load_more_anchor = Some(self.message_scroll_handle.top_item());
            self.loading_more = true;
            self.app_state.dispatch(app_state::StateCmd::LoadMore {
                addr,
                before_id,
                limit: app_state::LOAD_MORE_LIMIT,
            });
        }
    }

    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("chat.search_placeholder").to_string())
        });
        // 1.1 起多行输入使用独立的 TextareaState；1~6 行随内容自动增高。
        let compose_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 6)
                .placeholder(t!("composer.placeholder").to_string())
        });

        logic::ensure_started();
        // 状态实例在 `ensure_started` 中同步创建；注入 GPUI Global 供设置窗口等
        // 任意主线程代码读取，UI 侧不再触碰任何全局静态（中期项 1）。
        let app_state = app_state::app_state().clone();
        cx.set_global(app_state::AppStateGlobal(app_state.clone()));

        let ui_state = cx.new(|_| UiState {
            conversations: Vec::new(),
            messages_by_conversation: HashMap::new(),
            unread: HashMap::new(),
            users: Vec::new(),
            has_more: HashMap::new(),
        });

        let mut this = Self {
            ui_state,
            search_input,
            compose_input,
            message_scroll_handle: ScrollHandle::default(),
            conversation_scroll_handle: ScrollHandle::default(),
            selected_id: None,
            search_text: String::new(),
            compose_text: String::new(),
            search_focused: false,
            compose_focused: false,
            file_drag_over: false,
            file_drag_files: 0,
            file_drag_dirs: 0,
            app_state,
            pending_scroll_to_bottom_frames: 0,
            stick_to_bottom: true,
            loading_more: false,
            load_more_anchor: None,
            close_dialog_open: false,
            close_remember: false,
            quitting: false,
            tray_unread_synced: 0,
            _subscriptions: Vec::new(),
            _tasks: Vec::new(),
        };

        // 用窗口级系统外观再校准一次主题（启动早期 main 中只能读 App 级外观）。
        let startup_theme = logic::get_config().theme;
        apply_theme_mode(startup_theme, Some(window), cx);

        // 跟随系统模式下，Windows 浅色/深色切换时即时换肤并刷新主窗口。
        let appearance_entity = cx.entity().downgrade();
        let appearance_sub = window.observe_window_appearance(move |window, app| {
            let theme = logic::get_config().theme;
            if theme == ThemeMode::System {
                apply_theme_mode(theme, Some(window), app);
                if let Some(entity) = appearance_entity.upgrade() {
                    let _ = entity.update(app, |_shell, cx| cx.notify());
                }
            }
        });
        this._subscriptions.push(appearance_sub);

        // 系统托盘：从 raw-window-handle 取出主窗口 HWND 注入托盘模块（仅 Windows）。
        #[cfg(target_os = "windows")]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(handle) = window.window_handle()
                && let RawWindowHandle::Win32(win32_handle) = handle.as_raw()
            {
                let hwnd = win32_handle.hwnd.get() as isize;
                // 先设置任务栏/Alt+Tab 窗口图标（EXE 资源 id=1），再初始化托盘。
                tray::apply_window_icon(hwnd);
                tray::init(hwnd);
            }
        }

        // 拦截窗口关闭（标题栏 X 在 Windows 上经 WM_CLOSE 到达此守卫；托盘菜单
        // “退出”也投递 WM_CLOSE）。依据持久化的 close_behavior 决定弹窗、驻留
        // 托盘或放行退出；返回 false 会取消本次关闭。
        let close_entity = cx.entity();
        window.on_window_should_close(&*cx, move |_window, app| {
            close_entity.update(app, |shell, shell_cx| {
                if shell.quitting || tray::quitting() {
                    return true;
                }
                match config::load_config().close_behavior {
                    CloseBehavior::Exit => {
                        shell.quitting = true;
                        true
                    }
                    CloseBehavior::Tray => {
                        // 托盘驻留目前仅 Windows 有真实实现；macOS/Linux 的托盘模块是空 stub，
                        // 若继续取消关闭，hide 是空操作，用户会得到一个关不掉也藏不起来的窗口。
                        #[cfg(target_os = "windows")]
                        {
                            tray::hide_main_window();
                            false
                        }
                        #[cfg(not(target_os = "windows"))]
                        {
                            true
                        }
                    }
                    CloseBehavior::Ask => {
                        shell.close_dialog_open = true;
                        shell_cx.notify();
                        false
                    }
                }
            })
        });

        let search_sub = cx.subscribe_in(
            &this.search_input,
            window,
            |this, input_state, event, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.search_text = input_state.read(cx).value().to_string();
                    cx.notify();
                }
                if matches!(event, InputEvent::Focus) {
                    this.search_focused = true;
                    cx.notify();
                } else if matches!(event, InputEvent::Blur) {
                    this.search_focused = false;
                    cx.notify();
                }
            },
        );
        this._subscriptions.push(search_sub);

        let compose_sub = cx.subscribe_in(
            &this.compose_input,
            window,
            |this, input_state, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.compose_text = input_state.read(cx).value().to_string();
                    cx.notify();
                }
                if matches!(event, InputEvent::Focus) {
                    this.compose_focused = true;
                    cx.notify();
                } else if matches!(event, InputEvent::Blur) {
                    this.compose_focused = false;
                    cx.notify();
                }
                // Enter 发送；Shift+Enter 由多行编辑器插入换行。
                if matches!(
                    event,
                    InputEvent::PressEnter {
                        secondary: false,
                        shift: false
                    }
                ) {
                    this.compose_text = input_state.read(cx).value().to_string();
                    this.send_current_message(window, cx);
                }
            },
        );
        this._subscriptions.push(compose_sub);

        // UiState → ChatShell：数据变化通知 + 选中会话的自动滚动策略。
        let ui_sub = cx.subscribe_in(&this.ui_state, window, |this, _, event, window, cx| {
            log::info!("chat_shell: UiEvent {:?}", event);
            match event {
                UiEvent::MessageAdded { conv_id } => {
                    if this.selected_id.as_ref() == Some(conv_id) && this.stick_to_bottom {
                        this.pending_scroll_to_bottom_frames = 2;
                    }
                    // 桌面通知：仅对方发来的消息，且主窗口隐藏/非前台时弹出，
                    // 避免用户正在看会话时重复打扰。
                    let incoming = this.ui_state.read(cx).messages_for(conv_id).last().cloned();
                    if let Some(message) = incoming
                        && !message.is_me
                        && !tray::is_main_window_active()
                    {
                        let sender = this
                            .ui_state
                            .read(cx)
                            .conversation(conv_id)
                            .map(|conv| conv.name.clone())
                            .unwrap_or_else(|| message.from.to_string());
                        tray::notify(&sender, &display_text(&message));
                    }
                }
                UiEvent::SettingsChanged => {
                    this.update_localized_placeholders(window, cx);
                    // 托盘右键菜单与 tooltip 跟随新语言重建。
                    tray::refresh_menu_language();
                }
                UiEvent::MessagesLoaded { conv_id, count } => {
                    // 恢复视口：新行插到列表头部，原锚点行（派发时顶部可见）
                    // 位移到 anchor+count，FirstVisible 策略最小滚动保持可见。
                    if this.selected_id.as_ref() == Some(conv_id) {
                        if this.stick_to_bottom {
                            // 处于底部（内容不足一屏自动加载等）：保持钉底，
                            // 否则加载完历史后视口会停在最旧消息处。
                            this.message_scroll_handle.scroll_to_bottom();
                        } else if let Some(anchor) = this.load_more_anchor {
                            this.message_scroll_handle.scroll_to_item(anchor + count);
                        }
                    }
                    // 节流与锚点复位；若结果对应已切换的会话，select_conversation
                    // 已重置过这两个标记，这里再清一次无副作用。
                    this.load_more_anchor = None;
                    this.loading_more = false;
                }
                UiEvent::Changed => {}
            }
            // 任何 UiState 变化后都校准一次托盘角标（内部仅在总数变化时重建图标）。
            this.sync_tray_badge(cx);
            cx.notify();
        });
        this._subscriptions.push(ui_sub);

        // 状态 actor → UiState 桥接：actor 推 StateDelta，本任务在主线程
        // 应用到 UiState Entity 并经 EventEmitter 通知。替代原先的 250ms 轮询。
        if let Some(mut delta_rx) = this.app_state.take_delta_rx() {
            let ui_state = this.ui_state.clone();
            let bridge = cx.spawn_in(window, async move |_, cx| {
                while let Some(delta) = delta_rx.recv().await {
                    let _ = ui_state.update_in(cx, |state, _, cx| state.apply(delta, cx));
                }
            });
            this._tasks.push(bridge);
        }

        this
    }

    pub(crate) fn select_conversation(&mut self, conv_id: String, cx: &mut Context<Self>) {
        self.selected_id = Some(conv_id.clone());
        self.ui_state.update(cx, |state, _| {
            if let Some(conv) = state.conversations.iter_mut().find(|c| c.id == conv_id) {
                conv.unread = 0;
            }
        });
        if let Ok(addr) = conv_id.parse::<SocketAddr>() {
            self.app_state
                .dispatch(app_state::StateCmd::ClearUnread { addr });
        }
        self.message_scroll_handle.scroll_to_bottom();
        // 切换会话：清掉上翻加载的在途标记，避免旧会话的结果污染新会话。
        self.loading_more = false;
        self.load_more_anchor = None;
        self.sync_tray_badge(cx);
        cx.notify();
    }

    /// 关闭确认遮罩：CloseBehavior::Ask 时点 X / 系统 WM_CLOSE 触发。
    /// 提供“最小化到托盘”“直接退出”与“不再询问”记忆；视觉沿用深色卡片令牌。
    fn render_close_dialog(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let remember = self.close_remember;

        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(design::hexa(0x000000, 0.55))
            // 点击遮罩空白处等同取消。
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.close_dialog_open = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(420.))
                    .v_flex()
                    .gap_4()
                    .p_6()
                    .rounded(px(14.))
                    .bg(design::c(design::CARD_BG()))
                    .border_1()
                    .border_color(design::c(design::HAIRLINE()))
                    .shadow_sm()
                    // 阻止卡片内按下事件冒泡到遮罩而误关闭。
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .v_flex()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_base()
                                    .font_semibold()
                                    .text_color(design::c(design::TEXT_STRONG()))
                                    .child(t!("close_dialog.title").to_string()),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(design::c(design::TEXT_MUTED()))
                                    .child(t!("close_dialog.description").to_string()),
                            ),
                    )
                    .child(
                        div()
                            .id("close-remember-toggle")
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.close_remember = !this.close_remember;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .size(px(16.))
                                    .flex_none()
                                    .rounded(px(4.))
                                    .border_1()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(remember, |box_el| {
                                        box_el
                                            .bg(design::c(design::BRAND()))
                                            .border_color(design::c(design::BRAND()))
                                            .child(
                                                Icon::new(IconName::Check)
                                                    .size(px(11.))
                                                    .text_color(design::c(design::ON_BRAND())),
                                            )
                                    })
                                    .when(!remember, |box_el| {
                                        box_el
                                            .bg(design::c(design::SURFACE_RAISED()))
                                            .border_color(design::c(design::HAIRLINE_STRONG()))
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(design::c(design::TEXT_MUTED()))
                                    .child(t!("close_dialog.remember").to_string()),
                            ),
                    )
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("close-dialog-cancel")
                                    .small()
                                    .ghost()
                                    .label(t!("close_dialog.cancel").to_string())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_dialog_open = false;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("close-dialog-exit")
                                    .small()
                                    .danger()
                                    .label(t!("close_dialog.exit").to_string())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.close_remember {
                                            let mut config = config::load_config();
                                            config.close_behavior = CloseBehavior::Exit;
                                            let _ = config::save_config(&config);
                                        }
                                        this.close_dialog_open = false;
                                        this.quitting = true;
                                        // Windows 投递 WM_CLOSE 走关闭守卫与 ChatShell::drop，
                                        // 不直接 process::exit，以保留下线广播；
                                        // 其他平台 request_quit 是空 stub，直接走 graceful
                                        // shutdown（内部先广播 BR_EXIT 再 process::exit）。
                                        #[cfg(target_os = "windows")]
                                        tray::request_quit();
                                        #[cfg(not(target_os = "windows"))]
                                        logic::shutdown();
                                        cx.notify();
                                    })),
                            )
                            // 「最小化到托盘」仅 Windows 有真实托盘；macOS/Linux 不显示该按钮，
                            // 用户通过「直接退出」关闭（关闭守卫也会把遗留的 Tray 配置按退出放行）。
                            .when(cfg!(target_os = "windows"), |row| {
                                row.child(
                                    Button::new("close-dialog-hide")
                                        .small()
                                        .primary()
                                        .label(t!("close_dialog.hide").to_string())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if this.close_remember {
                                                let mut config = config::load_config();
                                                config.close_behavior = CloseBehavior::Tray;
                                                let _ = config::save_config(&config);
                                            }
                                            this.close_dialog_open = false;
                                            tray::hide_main_window();
                                            cx.notify();
                                        })),
                                )
                            }),
                    ),
            )
    }

    pub(crate) fn send_current_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.compose_text.trim().to_string();
        if text.is_empty() {
            return;
        }

        let Some(conv_id) = self.selected_id.clone() else {
            return;
        };
        if let Ok(to) = conv_id.parse::<SocketAddr>() {
            logic::send_text(to, text, &self.app_state);
        }
        self.compose_text.clear();
        self.compose_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        cx.notify();
    }

    pub(crate) fn send_files_for_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conv_id) = self.selected_id.clone() else {
            return;
        };
        let Ok(to) = conv_id.parse::<SocketAddr>() else {
            return;
        };
        let app_state = self.app_state.clone();
        cx.spawn_in(window, async move |_, _| {
            let Some(paths) = rfd::AsyncFileDialog::new().pick_files().await else {
                return;
            };
            let selected = paths
                .into_iter()
                .map(|p| p.path().to_string_lossy().to_string())
                .collect::<Vec<_>>();
            if !selected.is_empty() {
                logic::send_files(to, selected, &app_state);
            }
        })
        .detach();
    }

    pub(crate) fn send_folder_for_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conv_id) = self.selected_id.clone() else {
            return;
        };
        let Ok(to) = conv_id.parse::<SocketAddr>() else {
            return;
        };
        let app_state = self.app_state.clone();
        cx.spawn_in(window, async move |_, _| {
            let Some(folder) = rfd::AsyncFileDialog::new().pick_folder().await else {
                return;
            };
            logic::send_folder(to, folder.path().to_string_lossy().to_string(), &app_state);
        })
        .detach();
    }

    /// 操作系统文件拖拽在窗口内移动：GPUI 把 OS 拖放转成值为
    /// [`ExternalPaths`] 的内部拖拽，capture 阶段的 drag_move 监听不做
    /// hover 门控，因此挂在根元素上即可收到全窗口的移动事件。
    pub(crate) fn handle_external_drag_move(
        &mut self,
        event: &DragMoveEvent<ExternalPaths>,
        cx: &mut Context<Self>,
    ) {
        let Some(paths) = event.dragged_item().downcast_ref::<ExternalPaths>() else {
            return;
        };
        let (files, dirs) = classify_external_paths(paths);
        // drag_move 触发频率很高，仅在进入或计数变化时刷新。
        if !self.file_drag_over
            || self.file_drag_files != files
            || self.file_drag_dirs != dirs
        {
            self.file_drag_over = true;
            self.file_drag_files = files;
            self.file_drag_dirs = dirs;
            cx.notify();
        }
    }

    /// OS 拖拽离开窗口（在窗口外松开）：隐藏遮罩并复位计数。
    pub(crate) fn handle_external_drag_exit(&mut self, cx: &mut Context<Self>) {
        if self.file_drag_over {
            self.file_drag_over = false;
            self.file_drag_files = 0;
            self.file_drag_dirs = 0;
            cx.notify();
        }
    }

    /// 在聊天窗口松开鼠标落下文件 / 文件夹：
    /// 普通文件合并为一批 SENDMSG（与附件按钮同一路径），
    /// 每个顶层目录分别走文件夹递归发送。
    pub(crate) fn handle_external_paths_drop(
        &mut self,
        paths: &ExternalPaths,
        cx: &mut Context<Self>,
    ) {
        self.file_drag_over = false;
        self.file_drag_files = 0;
        self.file_drag_dirs = 0;
        cx.notify();

        let Some(conv_id) = self.selected_id.clone() else {
            return;
        };
        let Ok(to) = conv_id.parse::<SocketAddr>() else {
            return;
        };

        let mut files: Vec<String> = Vec::new();
        let mut dirs: Vec<String> = Vec::new();
        for path in paths.paths() {
            let path_str = path.to_string_lossy().to_string();
            if path.is_dir() {
                dirs.push(path_str);
            } else if path.is_file() {
                files.push(path_str);
            }
        }
        if !files.is_empty() {
            logic::send_files(to, files, &self.app_state);
        }
        for dir in dirs {
            logic::send_folder(to, dir, &self.app_state);
        }
    }

    pub(crate) fn receive_attachment(
        &mut self,
        peer: SocketAddr,
        transfer: app_state::FileInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if transfer.saved {
            return;
        }
        let app_state = self.app_state.clone();
        cx.spawn_in(window, async move |_, _| {
            if transfer.is_dir {
                let Some(parent) = rfd::AsyncFileDialog::new().pick_folder().await else {
                    return;
                };
                let save_path = parent
                    .path()
                    .join(&transfer.name)
                    .to_string_lossy()
                    .to_string();
                logic::download_folder(
                    peer,
                    transfer.packet_no,
                    transfer.file_id,
                    save_path,
                    &app_state,
                );
            } else {
                let Some(path) = rfd::AsyncFileDialog::new()
                    .set_file_name(&transfer.name)
                    .save_file()
                    .await
                else {
                    return;
                };
                logic::download_file(
                    peer,
                    transfer.packet_no,
                    transfer.file_id,
                    transfer.size,
                    path.path().to_string_lossy().to_string(),
                    &app_state,
                );
            }
        })
        .detach();
    }

    pub(crate) fn open_transfer_in_folder(&mut self, transfer: app_state::FileInfo) {
        if let Some(path) = transfer.local_path {
            logic::open_in_folder(path, transfer.is_dir);
        }
    }

    pub(crate) fn cancel_transfer(
        &mut self,
        peer: SocketAddr,
        transfer: app_state::FileInfo,
        from_me: bool,
    ) {
        if from_me {
            logic::cancel_upload(peer, transfer.packet_no, transfer.file_id, &self.app_state);
        } else {
            logic::cancel_download(peer, transfer.packet_no, transfer.file_id, &self.app_state);
        }
    }

    pub(crate) fn retry_message(&mut self, message: app_state::ChatMessage) {
        if !message.failed {
            return;
        }
        let file = message
            .file
            .as_ref()
            .and_then(|f| f.local_path.clone().map(|p| (p, f.is_dir)));
        logic::retry_message(
            message.id,
            peer_addr(&message),
            display_text(&message),
            file,
            &self.app_state,
        );
    }
}

impl Drop for ChatShell {
    fn drop(&mut self) {
        logic::shutdown();
    }
}

/// 统计拖入路径中的普通文件与顶层文件夹数量（文件夹不展开计数内部条目）。
fn classify_external_paths(paths: &ExternalPaths) -> (usize, usize) {
    let mut files = 0usize;
    let mut dirs = 0usize;
    for path in paths.paths() {
        if path.is_dir() {
            dirs += 1;
        } else {
            files += 1;
        }
    }
    (files, dirs)
}

impl Render for ChatShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 语言可能经设置界面或 MCP 工具变更：渲染时把原生标题对齐当前 locale。
        sync_native_title(window, &t!("app.brand").to_string());
        self.stick_to_bottom = self.is_message_scroll_near_bottom();
        // 列表首次填充后默认选中第一个会话（选择是 UI 本地态）；
        // 首次选中且该会话已有消息时滚到底部，保证启动首屏看到最新消息。
        if self.selected_id.is_none() {
            self.selected_id = self
                .ui_state
                .read(cx)
                .conversations()
                .first()
                .map(|c| c.id.clone());
            if self.stick_to_bottom
                && let Some(id) = self.selected_id.as_ref()
                && !self.ui_state.read(cx).messages_for(id).is_empty()
            {
                self.pending_scroll_to_bottom_frames = 2;
            }
        }
        self.clear_selected_unread_if_needed(cx);
        self.maybe_load_more_history(cx);
        if self.pending_scroll_to_bottom_frames > 0 {
            self.message_scroll_handle.scroll_to_bottom();
            self.pending_scroll_to_bottom_frames -= 1;
            if self.pending_scroll_to_bottom_frames > 0 {
                cx.notify();
            }
        }
        // 标题栏右侧：本人头像（点击打开设置），与 rusty-teams 一致。
        let title_bar = chrome_title_bar().child(self.render_title_trailing(cx));
        let sidebar = self.render_sidebar(cx);
        let conversation_list = self.render_conversation_list(cx);
        let chat_area = self.render_chat_area(window, cx);

        // Rusty Teams 式全出血三栏：48px 标题栏之下，68px rail + 320px 会话
        // 列表 + 自适应聊天区，面板之间只用 1px 分割线，无浮动卡片/外边距。
        let main_root = div()
            .v_flex()
            .size_full()
            .bg(design::c(design::APP_BG()))
            .child(title_bar)
            .child(
                div()
                    .h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(sidebar)
                    .child(
                        div().v_flex().flex_1().min_w_0().h_full().child(
                            h_resizable("chat-content-resizable")
                                .child(
                                    resizable_panel()
                                        .size(px(320.))
                                        .size_range(px(264.)..px(460.))
                                        .flex_none()
                                        .child(
                                            div()
                                                .size_full()
                                                .bg(design::c(design::PANEL_BG()))
                                                .border_r_1()
                                                .border_color(design::c(design::HAIRLINE()))
                                                .overflow_hidden()
                                                .child(conversation_list),
                                        ),
                                )
                                .child(
                                    resizable_panel().child(
                                        div()
                                            .size_full()
                                            .min_w_0()
                                            .bg(design::c(design::CHAT_BG()))
                                            .overflow_hidden()
                                            .child(chat_area),
                                    ),
                                ),
                        ),
                    ),
            );

        // 最外层 relative 容器用于叠加关闭确认遮罩与文件拖放遮罩
        //（均为 absolute inset_0）。根元素同时承载 OS 文件拖放的三个
        // 监听：drag_move 全局 capture 触发、drop 按根 hitbox 命中、
        // file_drop_exit 处理拖出窗口取消。
        let mut root = div()
            .id("app-root")
            .relative()
            .size_full()
            .on_drag_move::<ExternalPaths>(cx.listener(|this, event, _window, cx| {
                this.handle_external_drag_move(event, cx);
            }))
            .on_drop::<ExternalPaths>(cx.listener(|this, paths, _window, cx| {
                this.handle_external_paths_drop(paths, cx);
            }))
            .on_file_drop_exit(cx.listener(|this, _event, _window, cx| {
                this.handle_external_drag_exit(cx);
            }))
            .child(main_root);
        if self.file_drag_over {
            root = root.child(self.render_file_drop_overlay(cx));
        }
        if self.close_dialog_open {
            root = root.child(self.render_close_dialog(cx));
        }
        root
    }
}
