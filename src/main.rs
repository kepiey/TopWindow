#![windows_subsystem = "windows"]

mod windows;

use std::path::PathBuf;

use std::time::{Duration, Instant};

use windows::{
    WindowInfo, current_process_foreground_window, enable_global_crosshair, focus_window,
    is_key_down, list_windows, pick_window_at_cursor, restore_global_crosshair, set_bounds,
    set_topmost,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_LBUTTON};

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, Theme, ThemeMode, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState, NumberInput},
    scroll::ScrollableElement as _,
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_kit::WindowControlArea;

const BUILTIN_PRESETS: [(i32, i32); 4] = [(1280, 720), (1366, 768), (1600, 900), (1920, 1080)];

fn presets_path() -> PathBuf {
    let root = std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    root.join("TopWindow").join("presets.txt")
}

fn load_custom_presets() -> Vec<(i32, i32)> {
    let Ok(text) = std::fs::read_to_string(presets_path()) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            let (width, height) = line.trim().split_once('x')?;
            let width = width.parse::<i32>().ok()?;
            let height = height.parse::<i32>().ok()?;
            (width > 0 && height > 0).then_some((width, height))
        })
        .collect()
}

#[derive(Clone, Copy)]
enum NoticeKind {
    Success,
    Error,
    Info,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppTheme {
    Auto,
    Light,
    Dark,
}

impl AppTheme {
    fn label(self) -> &'static str {
        match self {
            Self::Auto => "跟随系统",
            Self::Light => "亮色主题",
            Self::Dark => "暗色主题",
        }
    }
}

struct AppView {
    windows: Vec<WindowInfo>,
    custom_presets: Vec<(i32, i32)>,
    theme_mode: AppTheme,
    selected_hwnd: Option<usize>,
    search: Entity<InputState>,
    x_input: Entity<InputState>,
    y_input: Entity<InputState>,
    width_input: Entity<InputState>,
    height_input: Entity<InputState>,
    notice: Option<(NoticeKind, String)>,
    picking: bool,
    pick_started: Option<Instant>,
    pick_mouse_down: bool,
    pick_owner_hwnd: Option<usize>,
    pick_cursor_backup: Option<usize>,
    _search_subscription: Subscription,
    _appearance_subscription: Option<Subscription>,
}

impl AppView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索窗口标题或进程名..."));
        let x_input = cx.new(|cx| InputState::new(window, cx).default_value("0").step(10.));
        let y_input = cx.new(|cx| InputState::new(window, cx).default_value("0").step(10.));
        let width_input = cx.new(|cx| InputState::new(window, cx).default_value("0").step(10.));
        let height_input = cx.new(|cx| InputState::new(window, cx).default_value("0").step(10.));

        let search_subscription = cx.subscribe_in(&search, window, |this, input, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                let query = input.read(cx).value().trim().to_ascii_lowercase();
                if !query.is_empty() && !this.window_matches_query(this.selected_window(cx), &query)
                {
                    this.selected_hwnd = this
                        .windows
                        .iter()
                        .find(|candidate| Self::matches_query(candidate, &query))
                        .map(|candidate| candidate.hwnd);
                }
                cx.notify();
            }
        });

        let windows = list_windows();
        let selected_hwnd = windows.first().map(|window| window.hwnd);
        let mut this = Self {
            windows,
            custom_presets: load_custom_presets(),
            theme_mode: AppTheme::Auto,
            selected_hwnd,
            search,
            x_input,
            y_input,
            width_input,
            height_input,
            notice: None,
            picking: false,
            pick_started: None,
            pick_mouse_down: false,
            pick_owner_hwnd: None,
            pick_cursor_backup: None,
            _search_subscription: search_subscription,
            _appearance_subscription: None,
        };
        this.select_window(this.selected_hwnd.unwrap_or_default(), window, cx);
        this.apply_theme(window, cx);
        this
    }

    fn apply_theme(&self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = match self.theme_mode {
            AppTheme::Auto => ThemeMode::from(window.appearance()),
            AppTheme::Light => ThemeMode::Light,
            AppTheme::Dark => ThemeMode::Dark,
        };
        Theme::change(mode, Some(window), cx);
        cx.notify();
    }

    fn cycle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_dark = match self.theme_mode {
            AppTheme::Auto => ThemeMode::from(window.appearance()).is_dark(),
            AppTheme::Light => false,
            AppTheme::Dark => true,
        };
        self.set_theme(
            if is_dark {
                AppTheme::Light
            } else {
                AppTheme::Dark
            },
            window,
            cx,
        );
    }

    fn set_theme(&mut self, mode: AppTheme, window: &mut Window, cx: &mut Context<Self>) {
        self.theme_mode = mode;
        self.apply_theme(window, cx);
        self.set_notice(NoticeKind::Info, format!("主题：{}", mode.label()), cx);
    }

    fn selected_window(&self, cx: &App) -> Option<&WindowInfo> {
        self.selected_hwnd
            .and_then(|hwnd| self.windows.iter().find(|window| window.hwnd == hwnd))
            .or_else(|| {
                let _ = cx;
                self.windows.first()
            })
    }

    fn matches_query(window: &WindowInfo, query: &str) -> bool {
        query.is_empty()
            || window.title.to_ascii_lowercase().contains(query)
            || window.process.to_ascii_lowercase().contains(query)
    }

    fn window_matches_query(&self, window: Option<&WindowInfo>, query: &str) -> bool {
        window.is_some_and(|window| Self::matches_query(window, query))
    }

    fn filtered_windows(&self, cx: &App) -> Vec<&WindowInfo> {
        let query = self.search.read(cx).value().trim().to_ascii_lowercase();
        self.windows
            .iter()
            .filter(|window| Self::matches_query(window, &query))
            .collect()
    }

    fn select_window(&mut self, hwnd: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.windows.iter().find(|item| item.hwnd == hwnd) else {
            return;
        };
        let values = (target.x, target.y, target.width, target.height);
        self.selected_hwnd = Some(hwnd);
        self.write_inputs(values, window, cx);
        cx.notify();
    }

    fn write_inputs(
        &mut self,
        values: (i32, i32, i32, i32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        Self::write_input(&self.x_input, values.0.to_string(), window, cx);
        Self::write_input(&self.y_input, values.1.to_string(), window, cx);
        Self::write_input(&self.width_input, values.2.to_string(), window, cx);
        Self::write_input(&self.height_input, values.3.to_string(), window, cx);
    }

    fn write_input(
        input: &Entity<InputState>,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        input.update(cx, |state, cx| state.set_value(value, window, cx));
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut previous = self.selected_hwnd;
        self.windows = list_windows();
        if !previous.is_some_and(|hwnd| self.windows.iter().any(|item| item.hwnd == hwnd)) {
            previous = None;
        }
        let selected = previous.or_else(|| self.windows.first().map(|item| item.hwnd));
        self.selected_hwnd = selected;
        if let Some(hwnd) = selected {
            self.select_window(hwnd, window, cx);
        } else {
            cx.notify();
        }
    }

    fn read_number(input: &Entity<InputState>, label: &str, cx: &App) -> Result<i32, String> {
        let value = input.read(cx).value();
        value
            .trim()
            .parse::<i32>()
            .map_err(|_| format!("{label}必须是整数"))
    }

    fn toggle_topmost(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.selected_window(cx).cloned() else {
            self.set_notice(NoticeKind::Error, "请先选择一个窗口", cx);
            return;
        };
        let next = !target.topmost;
        match set_topmost(target.hwnd, next) {
            Ok(()) => {
                self.refresh(window, cx);
                let action = if next { "已置顶" } else { "已取消置顶" };
                self.set_notice(
                    NoticeKind::Success,
                    format!("{action}：{}", target.title),
                    cx,
                );
            }
            Err(error) => self.set_notice(NoticeKind::Error, error, cx),
        }
    }

    fn apply_bounds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hwnd) = self.selected_hwnd else {
            self.set_notice(NoticeKind::Error, "请先选择一个窗口", cx);
            return;
        };
        let x = match Self::read_number(&self.x_input, "X", cx) {
            Ok(value) => value,
            Err(error) => {
                self.set_notice(NoticeKind::Error, error, cx);
                return;
            }
        };
        let y = match Self::read_number(&self.y_input, "Y", cx) {
            Ok(value) => value,
            Err(error) => {
                self.set_notice(NoticeKind::Error, error, cx);
                return;
            }
        };
        let width = match Self::read_number(&self.width_input, "宽度", cx) {
            Ok(value) => value,
            Err(error) => {
                self.set_notice(NoticeKind::Error, error, cx);
                return;
            }
        };
        let height = match Self::read_number(&self.height_input, "高度", cx) {
            Ok(value) => value,
            Err(error) => {
                self.set_notice(NoticeKind::Error, error, cx);
                return;
            }
        };

        match set_bounds(hwnd, x, y, width, height) {
            Ok(()) => {
                self.refresh(window, cx);
                self.set_notice(
                    NoticeKind::Success,
                    format!("已调整窗口为 {width} × {height}"),
                    cx,
                );
            }
            Err(error) => self.set_notice(NoticeKind::Error, error, cx),
        }
    }

    fn apply_preset(&mut self, preset: (i32, i32), window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.selected_window(cx).cloned() else {
            self.set_notice(NoticeKind::Error, "请先选择一个窗口", cx);
            return;
        };
        let (width, height) = preset;
        let x = target.x + (target.width - width) / 2;
        let y = target.y + (target.height - height) / 2;
        match set_bounds(target.hwnd, x, y, width, height) {
            Ok(()) => {
                self.refresh(window, cx);
                self.set_notice(
                    NoticeKind::Success,
                    format!("已应用预设 {width} × {height}"),
                    cx,
                );
            }
            Err(error) => self.set_notice(NoticeKind::Error, error, cx),
        }
    }

    fn start_picking(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.picking {
            return;
        }
        self.picking = true;
        self.pick_started = Some(Instant::now());
        self.pick_mouse_down = false;
        self.pick_owner_hwnd = current_process_foreground_window();
        self.pick_cursor_backup = enable_global_crosshair();
        self.set_notice(NoticeKind::Info, "拾取中：点击目标窗口，Esc 取消", cx);
    }

    fn dispatch_pick_result(
        &self,
        hwnd: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handle = window.window_handle();
        let view = cx.weak_entity();
        cx.spawn(async move |_, cx| {
            let _ = handle.update(cx, |_, window, cx| {
                let _ = view.update(cx, |this, cx| this.finish_picking(hwnd, window, cx));
            });
        })
        .detach();
    }

    fn finish_picking(&mut self, hwnd: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.picking = false;
        if let Some(cursor) = self.pick_cursor_backup.take() {
            restore_global_crosshair(cursor);
        }
        if let Some(owner) = self.pick_owner_hwnd.take() {
            focus_window(owner);
        }
        match hwnd {
            Some(hwnd) => {
                self.refresh(window, cx);
                if let Some(target) = self.windows.iter().find(|item| item.hwnd == hwnd) {
                    let title = target.title.clone();
                    self.select_window(hwnd, window, cx);
                    self.set_notice(NoticeKind::Success, format!("已拾取窗口：{title}"), cx);
                } else {
                    self.set_notice(NoticeKind::Error, "无法拾取该窗口", cx);
                }
            }
            None => self.set_notice(NoticeKind::Info, "已取消拾取", cx),
        }
    }

    fn save_custom_presets(&self) {
        let path = presets_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let text = self
            .custom_presets
            .iter()
            .map(|(width, height)| format!("{width}x{height}"))
            .collect::<Vec<_>>()
            .join("\n");
        let _ = std::fs::write(path, text);
    }

    fn add_current_preset(&mut self, cx: &mut Context<Self>) {
        let width = match Self::read_number(&self.width_input, "宽度", cx) {
            Ok(value) => value,
            Err(error) => {
                self.set_notice(NoticeKind::Error, error, cx);
                return;
            }
        };
        let height = match Self::read_number(&self.height_input, "高度", cx) {
            Ok(value) => value,
            Err(error) => {
                self.set_notice(NoticeKind::Error, error, cx);
                return;
            }
        };
        if width <= 0 || height <= 0 {
            self.set_notice(NoticeKind::Error, "宽度和高度必须大于 0", cx);
            return;
        }
        if BUILTIN_PRESETS.contains(&(width, height))
            || self.custom_presets.contains(&(width, height))
        {
            self.set_notice(NoticeKind::Info, "该尺寸已在常用尺寸中", cx);
            return;
        }
        self.custom_presets.push((width, height));
        self.save_custom_presets();
        self.set_notice(
            NoticeKind::Success,
            format!("已添加自定义尺寸 {width} × {height}"),
            cx,
        );
    }

    fn remove_preset(&mut self, preset: (i32, i32), cx: &mut Context<Self>) {
        self.custom_presets.retain(|item| *item != preset);
        self.save_custom_presets();
        self.set_notice(
            NoticeKind::Info,
            format!("已删除自定义尺寸 {} × {}", preset.0, preset.1),
            cx,
        );
    }

    fn set_notice(&mut self, kind: NoticeKind, message: impl Into<String>, cx: &mut Context<Self>) {
        self.notice = Some((kind, message.into()));
        cx.notify();
    }

    fn number_field(
        label: &'static str,
        state: &Entity<InputState>,
        foreground: Hsla,
        muted: Hsla,
        border: Hsla,
    ) -> impl IntoElement {
        v_flex()
            .gap_1()
            .child(div().text_xs().text_color(muted).child(label))
            .child(
                div().w(px(120.)).child(
                    NumberInput::new(state)
                        .small()
                        .accessibility_label(label)
                        .border_1()
                        .border_color(border)
                        .text_color(foreground),
                ),
            )
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.picking {
            let down = is_key_down(VK_LBUTTON);
            let armed = self
                .pick_started
                .is_some_and(|started| started.elapsed() >= Duration::from_millis(400));
            if down && !self.pick_mouse_down && armed {
                self.pick_mouse_down = true;
                self.picking = false;
                self.dispatch_pick_result(pick_window_at_cursor(), window, cx);
            } else if !down {
                self.pick_mouse_down = false;
            }
            if self.picking && is_key_down(VK_ESCAPE) {
                self.picking = false;
                self.dispatch_pick_result(None, window, cx);
            }
        }

        let theme = cx.theme();
        let background = theme.background;
        let popover = theme.popover;
        let border = theme.border;
        let foreground = theme.foreground;
        let muted = theme.muted_foreground;
        let brand = Hsla::from(rgb(0x7C3AED));
        let success = theme.success;
        let danger = theme.danger;
        let info = theme.info;

        let visible = self.filtered_windows(cx);
        let visible_count = visible.len();
        let selected_hwnd = self.selected_hwnd;
        let selected = self.selected_window(cx).cloned();
        let topmost_count = self.windows.iter().filter(|item| item.topmost).count();
        let notice = self.notice.clone();

        let window_rows = visible
            .into_iter()
            .map(|window| {
                let hwnd = window.hwnd;
                let is_selected = selected_hwnd == Some(hwnd);
                let title = window.title.clone();
                let title_tip = title.clone();
                let process = window.process.clone();
                let detail_tip = format!("{process}  ·  HWND 0x{hwnd:X}");
                let detail_tip_row = detail_tip.clone();
                let geometry = format!(
                    "{} × {}  ·  X {}  Y {}",
                    window.width, window.height, window.x, window.y
                );
                let geometry_tip = geometry.clone();
                let is_topmost = window.topmost;
                let is_foreground = window.foreground;

                div()
                    .id(format!("window-row-{hwnd}"))
                    .w_full()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if is_selected {
                        brand.alpha(0.75)
                    } else {
                        border
                    })
                    .bg(if is_selected {
                        brand.alpha(0.1)
                    } else {
                        popover.alpha(0.72)
                    })
                    .px_3()
                    .py_2()
                    .gap_1()
                    .hover(|style| style.bg(popover.alpha(0.96)))
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.select_window(hwnd, _window, cx);
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .id(format!("window-title-{hwnd}"))
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(title_tip.clone()).build(window, cx)
                                    })
                                    .text_sm()
                                    .font_medium()
                                    .text_color(if is_selected {
                                        brand
                                    } else {
                                        foreground
                                    })
                                    .child(title),
                            )
                            .child(
                                h_flex()
                                    .flex_shrink_0()
                                    .gap_1()
                                    .when(is_foreground, |this| {
                                        this.child(
                                            div()
                                                .rounded_full()
                                                .bg(info.alpha(0.16))
                                                .px_2()
                                                .py_1()
                                                .text_xs()
                                                .text_color(info)
                                                .child("当前焦点"),
                                        )
                                    })
                                    .when(is_topmost, |this| {
                                        this.child(
                                            div()
                                                .rounded_full()
                                                .bg(brand.alpha(0.14))
                                                .px_2()
                                                .py_1()
                                                .text_xs()
                                                .text_color(brand)
                                                .child("置顶"),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id(format!("window-detail-{hwnd}"))
                            .w_full()
                            .truncate()
                            .tooltip(move |window, cx| {
                                Tooltip::new(detail_tip_row.clone()).build(window, cx)
                            })
                            .text_xs()
                            .text_color(muted)
                            .child(detail_tip),
                    )
                    .child(
                        div()
                            .id(format!("window-geometry-{hwnd}"))
                            .w_full()
                            .truncate()
                            .tooltip(move |window, cx| {
                                Tooltip::new(geometry_tip.clone()).build(window, cx)
                            })
                            .text_xs()
                            .text_color(muted)
                            .child(geometry),
                    )
            })
            .collect::<Vec<_>>();
        let rows_empty = window_rows.is_empty();

        let details = if let Some(window) = selected {
            let is_topmost = window.topmost;
            let topmost_label = if is_topmost {
                "取消置顶"
            } else {
                "设为置顶"
            };
            let status_label = if is_topmost {
                "已置顶"
            } else {
                "普通层级"
            };
            let status_color = if is_topmost { success } else { muted };
            let title = window.title.clone();
            let title_tip = title.clone();
            let process = window.process.clone();
            let hwnd = window.hwnd;
            let detail_tip = format!("{process}  ·  HWND 0x{hwnd:X}");
            let detail_tip_panel = detail_tip.clone();

            v_flex()
                .gap_3()
                .child(
                    div()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(border)
                        .bg(popover)
                        .p_4()
                        .gap_3()
                        .child(
                            h_flex()
                                .items_start()
                                .justify_between()
                                .gap_4()
                                .child(
                                    v_flex()
                                        .min_w_0()
                                        .gap_1()
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    Icon::new(IconName::WindowMaximize)
                                                        .small()
                                                        .flex_shrink_0()
                                                        .text_color(brand),
                                                )
                                                .child(
                                                    div()
                                                        .id("detail-title")
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .tooltip(move |window, cx| {
                                                            Tooltip::new(title_tip.clone())
                                                                .build(window, cx)
                                                        })
                                                        .text_lg()
                                                        .font_medium()
                                                        .text_color(foreground)
                                                        .child(title),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id("detail-hwnd")
                                                .w_full()
                                                .truncate()
                                                .tooltip(move |window, cx| {
                                                    Tooltip::new(detail_tip_panel.clone())
                                                        .build(window, cx)
                                                })
                                                .text_xs()
                                                .text_color(muted)
                                                .child(detail_tip),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(status_color.alpha(0.14))
                                        .px_3()
                                        .py_1()
                                        .text_xs()
                                        .text_color(status_color)
                                        .child(status_label),
                                ),
                        )
                        .child(div().h(px(1.)).w_full().bg(border))
                        .child(
                            Button::new("topmost-toggle")
                                .icon(if is_topmost {
                                    IconName::StarOff
                                } else {
                                    IconName::Star
                                })
                                .label(topmost_label)
                                .primary()
                                .w_full()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_topmost(window, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(border)
                        .bg(popover)
                        .p_4()
                        .gap_3()
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(Icon::new(IconName::ResizeCorner).small().text_color(brand))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_medium()
                                        .text_color(foreground)
                                        .child("位置与尺寸"),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_3()
                                .child(Self::number_field(
                                    "X",
                                    &self.x_input,
                                    foreground,
                                    muted,
                                    border,
                                ))
                                .child(Self::number_field(
                                    "Y",
                                    &self.y_input,
                                    foreground,
                                    muted,
                                    border,
                                ))
                                .child(Self::number_field(
                                    "宽度",
                                    &self.width_input,
                                    foreground,
                                    muted,
                                    border,
                                ))
                                .child(Self::number_field(
                                    "高度",
                                    &self.height_input,
                                    foreground,
                                    muted,
                                    border,
                                )),
                        )
                        .child(
                            Button::new("apply-bounds")
                                .icon(IconName::Check)
                                .label("应用尺寸")
                                .outline()
                                .w_full()
                                .mt_2()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.apply_bounds(window, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(border)
                        .bg(popover)
                        .p_4()
                        .gap_3()
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    Icon::new(IconName::LayoutDashboard)
                                        .small()
                                        .text_color(brand),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .font_medium()
                                        .text_color(foreground)
                                        .child("常用尺寸"),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .flex_wrap()
                                .children(BUILTIN_PRESETS.into_iter().map(|preset| {
                                    Button::new(format!("preset-{}-{}", preset.0, preset.1))
                                        .label(format!("{} × {}", preset.0, preset.1))
                                        .compact()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.apply_preset(preset, window, cx);
                                        }))
                                }))
                                .children(self.custom_presets.iter().copied().map(|preset| {
                                    h_flex()
                                        .gap_1()
                                        .child(
                                            Button::new(format!(
                                                "custom-preset-{}-{}",
                                                preset.0, preset.1
                                            ))
                                            .label(format!("{} × {}", preset.0, preset.1))
                                            .compact()
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.apply_preset(preset, window, cx);
                                            })),
                                        )
                                        .child(
                                            Button::new(format!(
                                                "remove-preset-{}-{}",
                                                preset.0, preset.1
                                            ))
                                            .icon(IconName::Close)
                                            .compact()
                                            .tooltip("删除该自定义尺寸")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.remove_preset(preset, cx);
                                            })),
                                        )
                                }))
                                .child(
                                    Button::new("add-preset")
                                        .icon(IconName::Plus)
                                        .label("添加当前尺寸")
                                        .compact()
                                        .tooltip("把上方输入的宽度和高度添加为常用尺寸")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.add_current_preset(cx);
                                        })),
                                ),
                        ),
                )
        } else {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_2()
                .child(Icon::new(IconName::CircleAlert).text_color(muted))
                .child(div().text_sm().text_color(muted).child("暂无可操作的窗口"))
        };

        let notice_element = if let Some((kind, message)) = notice {
            let (color, icon) = match kind {
                NoticeKind::Success => (success, IconName::CircleCheck),
                NoticeKind::Error => (danger, IconName::CircleAlert),
                NoticeKind::Info => (info, IconName::Info),
            };
            div()
                .rounded(px(10.))
                .border_1()
                .border_color(color.alpha(0.45))
                .bg(color.alpha(0.1))
                .px_4()
                .py_3()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(Icon::new(icon).small().text_color(color))
                        .child(div().text_sm().text_color(color).child(message)),
                )
        } else {
            div()
                .rounded(px(10.))
                .border_1()
                .border_color(border)
                .bg(popover.alpha(0.72))
                .px_4()
                .py_3()
                .text_xs()
                .text_color(muted)
                .child("选择窗口后可切换置顶、编辑坐标与尺寸；列表支持按标题或进程名搜索。")
        };

        v_flex()
            .id("app-root")
            .size_full()
            .bg(background)
            .text_color(foreground)
            .child(
                h_flex()
                    .h(px(36.))
                    .w_full()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .border_b_1()
                    .border_color(border)
                    .bg(popover)
                    .child(
                        h_flex()
                            .flex_1()
                            .items_center()
                            .gap_3()
                            .window_control_area(WindowControlArea::Drag)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(28.))
                                    .rounded(px(8.))
                                    .bg(brand.alpha(0.18))
                                    .child(
                                        svg()
                                            .data(include_bytes!("../assets/logo-mark.svg"))
                                            .size(px(22.))
                                            .text_color(brand)
                                            .id("app-logo"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .text_color(foreground)
                                    .child("TopWindow"),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .rounded_full()
                                    .bg(brand.alpha(0.12))
                                    .px_3()
                                    .py_1()
                                    .text_xs()
                                    .text_color(brand)
                                    .child(format!(
                                        "{} 个窗口 · {} 个置顶",
                                        self.windows.len(),
                                        topmost_count
                                    )),
                            )
                            .child(
                                Button::new("theme-mode")
                                    .icon(match self.theme_mode {
                                        AppTheme::Auto => IconName::Palette,
                                        AppTheme::Light => IconName::Sun,
                                        AppTheme::Dark => IconName::Moon,
                                    })
                                    .label(self.theme_mode.label())
                                    .compact()
                                    .tooltip(format!(
                                        "主题：{}（点击切换明暗）",
                                        self.theme_mode.label()
                                    ))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cycle_theme(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("refresh-windows")
                                    .icon(IconName::RefreshCw)
                                    .compact()
                                    .tooltip("刷新窗口列表")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.refresh(window, cx);
                                        this.set_notice(
                                            NoticeKind::Info,
                                            "窗口列表已刷新".to_string(),
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new("window-minimize")
                                    .icon(IconName::Minus)
                                    .compact()
                                    .tooltip("最小化")
                                    .on_click(cx.listener(|_, _, window, _| {
                                        window.minimize_window();
                                    })),
                            )
                            .child(
                                Button::new("window-zoom")
                                    .icon(if window.is_maximized() {
                                        IconName::Copy
                                    } else {
                                        IconName::Square
                                    })
                                    .compact()
                                    .tooltip(if window.is_maximized() {
                                        "还原"
                                    } else {
                                        "最大化"
                                    })
                                    .on_click(cx.listener(|_, _, window, _| {
                                        window.zoom_window();
                                    })),
                            )
                            .child(
                                Button::new("window-close")
                                    .icon(IconName::Close)
                                    .compact()
                                    .tooltip("关闭")
                                    .on_click(cx.listener(|_, _, window, _| {
                                        window.remove_window();
                                    })),
                            ),
                    ),
            )
            .child(
                div().flex_1().min_h_0().p_4().child(
                    h_flex()
                        .size_full()
                        .items_start()
                        .gap_4()
                        .child(
                            v_flex()
                                .w(px(350.))
                                .flex_shrink_0()
                                .h_full()
                                .gap_3()
                                .child(
                                    div()
                                        .rounded(px(12.))
                                        .border_1()
                                        .border_color(border)
                                        .bg(popover)
                                        .p_4()
                                        .gap_3()
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    h_flex()
                                                        .items_center()
                                                        .gap_2()
                                                        .child(
                                                            Icon::new(IconName::Search)
                                                                .small()
                                                                .text_color(brand),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_sm()
                                                                .font_medium()
                                                                .text_color(foreground)
                                                                .child("窗口列表"),
                                                        ),
                                                )
                                                .child(
                                                    h_flex()
                                                        .items_center()
                                                        .gap_2()
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(muted)
                                                                .child(format!("{} 项", visible_count)),
                                                        )
                                                        .child(
                                                            Button::new("pick-window")
                                                                .icon(IconName::Eye)
                                                                .label(if self.picking {
                                                                    "拾取中"
                                                                } else {
                                                                    "拾取窗口"
                                                                })
                                                                .compact()
                                                                .tooltip(
                                                                    "点击后在屏幕上点选要管理的窗口，Esc 取消",
                                                                )
                                                                .on_click(cx.listener(
                                                                    |this, _, window, cx| {
                                                                        this.start_picking(
                                                                            window, cx,
                                                                        );
                                                                    },
                                                                )),
                                                        ),
                                                ),
                                        )
                                        .child(
                                            Input::new(&self.search)
                                                .small()
                                                .cleanable(true)
                                                .aria_label("搜索窗口"),
                                        )
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(muted)
                                                        .child("外观"),
                                                )
                                                .child(
                                                    Button::new("theme-auto")
                                                        .label("跟随系统")
                                                        .compact()
                                                        .when(
                                                            self.theme_mode == AppTheme::Auto,
                                                            |button| button.primary(),
                                                        )
                                                        .on_click(cx.listener(|this, _, window, cx| {
                                                            this.set_theme(AppTheme::Auto, window, cx);
                                                        })),
                                                )
                                                .child(
                                                    Button::new("theme-light")
                                                        .label("亮色")
                                                        .compact()
                                                        .when(
                                                            self.theme_mode == AppTheme::Light,
                                                            |button| button.primary(),
                                                        )
                                                        .on_click(cx.listener(|this, _, window, cx| {
                                                            this.set_theme(AppTheme::Light, window, cx);
                                                        })),
                                                )
                                                .child(
                                                    Button::new("theme-dark")
                                                        .label("暗色")
                                                        .compact()
                                                        .when(
                                                            self.theme_mode == AppTheme::Dark,
                                                            |button| button.primary(),
                                                        )
                                                        .on_click(cx.listener(|this, _, window, cx| {
                                                            this.set_theme(AppTheme::Dark, window, cx);
                                                        })),
                                                ),
                                        ),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_h_0()
                                        .gap_2()
                                        .pr_3().overflow_y_scrollbar()
                                        .children(window_rows)
                                        .when(rows_empty, |this| {
                                            this.child(
                                                v_flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .py_8()
                                                    .gap_2()
                                                    .child(
                                                        Icon::new(IconName::Search)
                                                            .text_color(muted),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .text_color(muted)
                                                            .child("没有匹配的窗口"),
                                                    ),
                                            )
                                        }),
                                ),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .gap_4()
                                .pr_3().overflow_y_scrollbar()
                                .child(details)
                                .child(notice_element),
                        ),
                ),
            )
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: point(px(80.), px(60.)),
                    size: size(px(1040.), px(700.)),
                })),
                window_min_size: Some(size(px(980.), px(600.))),
                ..TitleBar::window_options()
            };

            gpui_kit::open_window(options, cx, |window, cx| {
                let view = cx.new(|cx| AppView::new(window, cx));
                let weak_view = view.downgrade();
                let appearance_subscription = window.observe_window_appearance(move |window, cx| {
                    if let Some(view) = weak_view.upgrade() {
                        view.update(cx, |this, cx| this.apply_theme(window, cx));
                    }
                });
                view.update(cx, |this, _| {
                    this._appearance_subscription = Some(appearance_subscription);
                });
                view
            })
            .detach_and_log_err(cx);
        });
}
