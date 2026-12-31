//! 系统托盘、桌面通知与主窗口 Win32 显隐/关闭桥接。
//!
//! tray-icon / muda / Toast 的回调运行在 Win32 消息分发路径上，不能直接访问
//! GPUI 实体。因此本模块只承担三类外向副作用：
//! 1. 纯 Win32 的窗口显示/前置/隐藏与 `WM_CLOSE` 投递；
//! 2. 托盘图标（含未读角标）重建与右键菜单；
//! 3. Windows Toast 桌面通知（点击后恢复主窗口）。
//!
//! 关闭决策（询问弹窗 / 驻留托盘 / 退出）由 `ChatShell` 注册的
//! `Window::on_window_should_close` 统一完成；托盘菜单“退出”通过
//! [`request_quit`] 置位 [`QUITTING`] 并投递 `WM_CLOSE`，复用同一条守卫路径，
//! 保证正常走 GPUI 窗口清理与 ipmsg 下线广播。

#[cfg(target_os = "windows")]
mod imp {
    use std::cell::RefCell;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};

    use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tauri_winrt_notification::Toast;
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, IsIconic, IsWindowVisible, PostMessageW, SW_HIDE, SW_RESTORE, SW_SHOW,
        SetForegroundWindow, ShowWindow, WM_CLOSE,
    };

    /// 托盘菜单/弹窗明确选择“退出”后置位，关闭守卫据此放行。
    static QUITTING: AtomicBool = AtomicBool::new(false);
    /// 主窗口 HWND（raw-window-handle 取出后注入）。
    static HWND: OnceLock<isize> = OnceLock::new();
    /// 事件 handler 与托盘实例只初始化一次。
    static INIT: std::sync::Once = std::sync::Once::new();

    // `TrayIcon` 内部是 `Rc<RefCell<_>>`（Win32 托盘属于创建它的线程），
    // 不能放进要求 `Send + Sync` 的 static；托盘只在 GPUI/UI 主线程创建与访问，
    // 故用 thread_local 保活，drop 时自动移除图标。
    thread_local! {
        static TRAY: RefCell<Option<TrayIcon>> = const { RefCell::new(None) };
    }

    pub(crate) fn init(hwnd_isize: isize) {
        let _ = HWND.set(hwnd_isize);
        INIT.call_once(|| {
            // 左键单击 / 双击托盘图标均恢复主窗口；右键使用 Builder 默认菜单。
            TrayIconEvent::set_event_handler(Some(|event: TrayIconEvent| match event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => show_main_window(),
                _ => {}
            }));

            MenuEvent::set_event_handler(Some(|event: MenuEvent| match event.id.0.as_str() {
                "tray-show" => show_main_window(),
                "tray-quit" => request_quit(),
                _ => {}
            }));

            let icon = build_icon(0).expect("build initial tray icon");
            let tray = TrayIconBuilder::new()
                .with_id("gpui-ipmsg-tray")
                .with_icon(icon)
                .with_tooltip(t!("tray.tooltip").to_string())
                .with_menu(Box::new(build_menu()))
                // 左键交给自定义 Click 事件恢复窗口，不弹菜单。
                .with_menu_on_left_click(false)
                .with_menu_on_right_click(true)
                .build()
                .expect("create tray icon");
            TRAY.with(|slot| *slot.borrow_mut() = Some(tray));
        });
    }

    /// 把 EXE 资源中 id=1 的品牌图标设置到主窗口（任务栏 / Alt+Tab / 标题栏）。
    /// GPUI 注册窗口类时可能沿用系统默认图标，因此在 HWND 创建后显式 WM_SETICON；
    /// 图标本体由 app.rc + resources/icon.ico 嵌入 EXE 资源段。
    pub(crate) fn apply_window_icon(hwnd_isize: isize) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, GetWindowLongPtrW, LoadImageW, SendMessageW, GWL_HINSTANCE,
            ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, SM_CXICON, SM_CXSMICON,
            SM_CYICON, SM_CYSMICON, WM_SETICON,
        };

        let hwnd = hwnd_isize as windows_sys::Win32::Foundation::HWND;
        unsafe {
            let hinstance = GetWindowLongPtrW(hwnd, GWL_HINSTANCE)
                as windows_sys::Win32::Foundation::HINSTANCE;
            // 对应 app.rc：`1 ICON "resources\\icon.ico"`。
            let icon_name = 1usize as *const u16;

            let small = LoadImageW(
                hinstance,
                icon_name,
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_DEFAULTCOLOR,
            );
            let big = LoadImageW(
                hinstance,
                icon_name,
                IMAGE_ICON,
                GetSystemMetrics(SM_CXICON),
                GetSystemMetrics(SM_CYICON),
                LR_DEFAULTCOLOR,
            );

            if !small.is_null() {
                let _ = SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, small as isize);
            }
            if !big.is_null() {
                let _ = SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, big as isize);
            }
        }
    }

    pub(crate) fn quitting() -> bool {
        QUITTING.load(Ordering::SeqCst)
    }

    /// 托盘菜单“退出”/关闭弹窗“直接退出”：置位标志后向主窗口投递 WM_CLOSE，
    /// 由 `on_window_should_close` 放行，避免 `process::exit` 跳过下线广播。
    pub(crate) fn request_quit() {
        QUITTING.store(true, Ordering::SeqCst);
        if let Some(hwnd) = hwnd() {
            unsafe {
                let _ = PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
    }

    pub(crate) fn show_main_window() {
        let Some(hwnd) = hwnd() else {
            return;
        };
        unsafe {
            // SW_HIDE 隐藏过的窗口 IsIconic 为 false，先按可见性恢复显示；
            // 最小化的窗口再 SW_RESTORE，最后抢前台（托盘输入事件允许前置）。
            if IsWindowVisible(hwnd) == 0 {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            if IsIconic(hwnd) != 0 {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
        }
    }

    pub(crate) fn hide_main_window() {
        if let Some(hwnd) = hwnd() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    /// 窗口当前对用户不可见（隐藏/最小化）或不是前台窗口时，新消息应弹通知。
    pub(crate) fn is_main_window_active() -> bool {
        let Some(hwnd) = hwnd() else {
            return true;
        };
        unsafe { IsWindowVisible(hwnd) != 0 && GetForegroundWindow() == hwnd }
    }

    /// 按总未读数重建托盘图标（0 为常态品牌图标）。
    pub(crate) fn set_unread(unread: u32) {
        TRAY.with(|slot| {
            let borrowed = slot.borrow();
            let Some(tray) = borrowed.as_ref() else {
                return;
            };
            match build_icon(unread) {
                Ok(icon) => {
                    let _ = tray.set_icon(Some(icon));
                }
                Err(error) => log::warn!("tray: build badge icon failed: {error}"),
            }
        });
    }

    /// 切换语言后用当前 locale 重建右键菜单（事件按 id 匹配，替换实例安全）。
    pub(crate) fn refresh_menu_language() {
        TRAY.with(|slot| {
            if let Some(tray) = slot.borrow().as_ref() {
                tray.set_menu(Some(Box::new(build_menu())));
                let _ = tray.set_tooltip(Some(t!("tray.tooltip").to_string()));
            }
        });
    }

    /// 弹一条 Windows Toast。debug 未安装运行时必须使用 PowerShell 的 AUMID，
    /// 否则开始菜单没有注册应用标识，通知会失败或没有图标。
    ///  show 可能涉及 WinRT 阻塞调用，放到独立线程，避免卡住 GPUI 主线程。
    pub(crate) fn notify(title: &str, body: &str) {
        let title = title.to_owned();
        let body = body.to_owned();
        std::thread::spawn(move || {
            let toast = Toast::new(Toast::POWERSHELL_APP_ID)
                .title(&title)
                .text1(&body)
                .on_activated(|_action| {
                    show_main_window();
                    Ok(())
                });
            if let Err(error) = toast.show() {
                log::warn!("tray: toast show failed: {error}");
            }
        });
    }

    fn hwnd() -> Option<windows_sys::Win32::Foundation::HWND> {
        HWND.get()
            .copied()
            .map(|value| value as *mut core::ffi::c_void)
    }

    fn build_menu() -> Menu {
        let menu = Menu::new();
        let show_item = MenuItem::with_id("tray-show", t!("tray.show").to_string(), true, None);
        let quit_item = MenuItem::with_id("tray-quit", t!("tray.quit").to_string(), true, None);
        let _ = menu.append(&show_item);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&quit_item);
        menu
    }

    // ── 纯代码生成的 32×32 RGBA 托盘图标（项目无 .ico/.rc 资源）────────────

    const ICON_SIZE: u32 = 32;
    const BRAND_RGBA: [u8; 4] = [206, 106, 59, 255]; // design::BRAND() #CE6A3B
    const WHITE_RGBA: [u8; 4] = [255, 255, 255, 255];
    const BADGE_RGBA: [u8; 4] = [229, 72, 66, 255]; // 小尺寸下略加深的警示红

    fn build_icon(unread: u32) -> Result<Icon, tray_icon::BadIcon> {
        let mut canvas = Canvas::new(ICON_SIZE);

        // 橙色圆角方块底 + 白色对话气泡（主体 + 左下尾巴 + 三个品牌色点）。
        canvas.fill_round_rect(0, 0, 31, 31, 7, BRAND_RGBA);
        canvas.fill_triangle((9, 19), (9, 25), (16, 19), WHITE_RGBA);
        canvas.fill_round_rect(6, 6, 25, 20, 5, WHITE_RGBA);
        canvas.fill_circle(11, 13, 2, BRAND_RGBA);
        canvas.fill_circle(16, 13, 2, BRAND_RGBA);
        canvas.fill_circle(21, 13, 2, BRAND_RGBA);

        if unread > 0 {
            draw_badge(&mut canvas, unread);
        }

        Icon::from_rgba(canvas.rgba, ICON_SIZE, ICON_SIZE)
    }

    /// 右下角未读角标：1~9 红圆 + 放大点阵数字；10~99 胶囊 + 两位数字；
    /// 99+ 仅红点（避免 tiny 尺寸下文字糊成一团）。
    fn draw_badge(canvas: &mut Canvas, unread: u32) {
        if unread <= 9 {
            let (cx, cy, radius) = (21, 21, 7);
            canvas.fill_circle(cx, cy, radius + 2, WHITE_RGBA);
            canvas.fill_circle(cx, cy, radius, BADGE_RGBA);
            // 3×5 字形按 2 倍绘制为 6×10。
            draw_glyph(canvas, unread as u8, cx - 3, cy - 5, 2, WHITE_RGBA);
        } else if unread <= 99 {
            let (x0, y0, x1, y1, radius) = (12, 15, 30, 27, 6);
            canvas.fill_round_rect(x0 - 2, y0 - 2, x1 + 2, y1 + 2, radius + 2, WHITE_RGBA);
            canvas.fill_round_rect(x0, y0, x1, y1, radius, BADGE_RGBA);
            let digits = unread.to_string();
            let gap = 1;
            let glyph_w = 3;
            let total_w = digits.len() as i32 * glyph_w + (digits.len() as i32 - 1) * gap;
            let mut x = 21 - total_w / 2;
            for ch in digits.chars() {
                draw_glyph(canvas, (ch as u8) - b'0', x, 19, 1, WHITE_RGBA);
                x += glyph_w + gap;
            }
        } else {
            let (cx, cy, radius) = (21, 21, 7);
            canvas.fill_circle(cx, cy, radius + 2, WHITE_RGBA);
            canvas.fill_circle(cx, cy, radius, BADGE_RGBA);
        }
    }

    /// 3×5 点阵数字（每字节低 3 位为一行，bit2 为最左像素）。
    const GLYPH_3X5: [[u8; 5]; 10] = [
        [0b111, 0b101, 0b101, 0b101, 0b111], // 0
        [0b010, 0b110, 0b010, 0b010, 0b111], // 1
        [0b111, 0b001, 0b111, 0b100, 0b111], // 2
        [0b111, 0b001, 0b111, 0b001, 0b111], // 3
        [0b101, 0b101, 0b111, 0b001, 0b001], // 4
        [0b111, 0b100, 0b111, 0b001, 0b111], // 5
        [0b111, 0b100, 0b111, 0b101, 0b111], // 6
        [0b111, 0b001, 0b010, 0b010, 0b010], // 7
        [0b111, 0b101, 0b111, 0b101, 0b111], // 8
        [0b111, 0b101, 0b111, 0b001, 0b111], // 9
    ];

    fn draw_glyph(canvas: &mut Canvas, digit: u8, x: i32, y: i32, scale: i32, color: [u8; 4]) {
        let Some(rows) = GLYPH_3X5.get(digit as usize) else {
            return;
        };
        for (row_idx, row) in rows.iter().enumerate() {
            for col in 0..3_i32 {
                if row & (1 << (2 - col)) != 0 {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            canvas.set(
                                x + col * scale + dx,
                                y + row_idx as i32 * scale + dy,
                                color,
                            );
                        }
                    }
                }
            }
        }
    }

    struct Canvas {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    }

    impl Canvas {
        fn new(size: u32) -> Self {
            Self {
                width: size,
                height: size,
                rgba: vec![0u8; (size * size * 4) as usize],
            }
        }

        fn set(&mut self, x: i32, y: i32, color: [u8; 4]) {
            if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
                return;
            }
            let index = ((y as u32 * self.width + x as u32) * 4) as usize;
            self.rgba[index..index + 4].copy_from_slice(&color);
        }

        fn fill_round_rect(
            &mut self,
            x0: i32,
            y0: i32,
            x1: i32,
            y1: i32,
            radius: i32,
            color: [u8; 4],
        ) {
            let radius = radius.min((x1 - x0 + 1) / 2).min((y1 - y0 + 1) / 2).max(0);
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let cx = x.clamp(x0 + radius, x1 - radius);
                    let cy = y.clamp(y0 + radius, y1 - radius);
                    let dx = x - cx;
                    let dy = y - cy;
                    if dx * dx + dy * dy <= radius * radius {
                        self.set(x, y, color);
                    }
                }
            }
        }

        fn fill_circle(&mut self, center_x: i32, center_y: i32, radius: i32, color: [u8; 4]) {
            for y in center_y - radius..=center_y + radius {
                for x in center_x - radius..=center_x + radius {
                    let dx = x - center_x;
                    let dy = y - center_y;
                    if dx * dx + dy * dy <= radius * radius {
                        self.set(x, y, color);
                    }
                }
            }
        }

        fn fill_triangle(
            &mut self,
            p0: (i32, i32),
            p1: (i32, i32),
            p2: (i32, i32),
            color: [u8; 4],
        ) {
            let min_x = p0.0.min(p1.0).min(p2.0);
            let max_x = p0.0.max(p1.0).max(p2.0);
            let min_y = p0.1.min(p1.1).min(p2.1);
            let max_y = p0.1.max(p1.1).max(p2.1);
            let edge = |p: (i32, i32), a: (i32, i32), b: (i32, i32)| -> i32 {
                (p.0 - b.0) * (a.1 - b.1) - (a.0 - b.0) * (p.1 - b.1)
            };
            for y in min_y..=max_y {
                for x in min_x..=max_x {
                    let p = (x, y);
                    let d1 = edge(p, p0, p1);
                    let d2 = edge(p, p1, p2);
                    let d3 = edge(p, p2, p0);
                    let has_negative = d1 < 0 || d2 < 0 || d3 < 0;
                    let has_positive = d1 > 0 || d2 > 0 || d3 > 0;
                    if !(has_negative && has_positive) {
                        self.set(x, y, color);
                    }
                }
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    pub(crate) fn init(_hwnd: isize) {}
    pub(crate) fn apply_window_icon(_hwnd: isize) {}
    pub(crate) fn quitting() -> bool {
        false
    }
    pub(crate) fn request_quit() {}
    pub(crate) fn hide_main_window() {}
    pub(crate) fn is_main_window_active() -> bool {
        true
    }
    pub(crate) fn set_unread(_unread: u32) {}
    pub(crate) fn refresh_menu_language() {}
    pub(crate) fn notify(_title: &str, _body: &str) {}
}

pub(crate) use imp::{
    apply_window_icon, hide_main_window, init, is_main_window_active, notify, quitting,
    refresh_menu_language, request_quit, set_unread,
};
