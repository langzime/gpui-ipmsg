#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
extern crate rust_i18n;

use gpui_kit::*;
use gpui_kit::component::{Root, TitleBar};
use gpui_kit::assets::AllAssets;

mod app_state;
mod chat_shell;
mod chat_area;
mod config;
mod conversation_list;
mod input_area;
mod ipmsg_core;
mod logic;
mod sidebar;
mod tray;
pub(crate) use chat_shell::ChatShell;

i18n!("locales", fallback = "zh-CN");

fn main() {
    let startup_config = config::load_config();
    let startup_theme = startup_config.theme;
    rust_i18n::set_locale(startup_config.ui_language.as_locale());

    // AllAssets 内嵌完整 Lucide 图标目录（默认 Assets 仅含 gpui-component 用到的子集）。
    let app = gpui_kit::application().with_assets(AllAssets);

    app.run(move |cx| {
        gpui_kit::init(cx);
        // 安装统一视觉主题（含用户配置的白天/深色偏好），必须在首个窗口构建前完成。
        chat_shell::apply_theme_mode(startup_theme, None, cx);

        // 使用 gpui-component TitleBar 配套选项：Windows 下去掉原生标题栏，
        // 由应用内全宽 Chrome 标题栏绘制品牌区与最小化/最大化/关闭按钮。
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(
                None,
                size(px(1000.), px(660.)),
                cx,
            )),
            ..TitleBar::window_options()
        };

        // gpui 0.3 起 open_window 为异步接口，返回 Task；主窗口无需持有句柄，detach 即可。
        cx.open_window(options, |window, cx| {
            let view = cx.new(|cx| ChatShell::new(window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        })
        .detach();
    });
}
