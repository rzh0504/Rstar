use cpui::{IconName, Style, Ui};

use crate::app::{LevelFilter, Rstar};
use crate::model::{LogLevel, LogLine};
use crate::widgets;

pub fn show(app: &mut Rstar, ui: &mut Ui<'_>) {
    let t = ui.theme();
    let query = app.log_ui.query.trim().to_lowercase();
    let level = app.log_ui.level;
    let reverse = app.log_ui.reverse;
    let mut open_dir = false;

    ui.column().fill().p(24.0).gap(14.0).children(|ui| {
        widgets::page_header(ui, "日志", "内核运行日志", |ui| {
            if ui
                .button("日志目录")
                .icon(IconName::FolderOpen)
                .outline()
                .clicked()
            {
                open_dir = true;
            }
            ui.toggle(&mut app.log_ui.reverse, "倒序")
                .icon(IconName::Sort)
                .outline();
            if ui
                .button("清空日志")
                .icon(IconName::Trash)
                .outline()
                .clicked()
            {
                app.core.logs.clear();
            }
        });

        ui.row().w_fill().items_center().gap(10.0).children(|ui| {
            ui.text_input(&mut app.log_ui.query)
                .placeholder("搜索日志内容")
                .icon(IconName::Search)
                .clearable()
                .w(280.0);
            ui.segmented(&mut app.log_ui.level)
                .small()
                .aria_label("日志级别")
                .children(|group| {
                    group.item(LevelFilter::All, "全部");
                    group.item(LevelFilter::Debug, "调试");
                    group.item(LevelFilter::Info, "信息");
                    group.item(LevelFilter::Warning, "警告");
                    group.item(LevelFilter::Error, "错误");
                });
            ui.spacer();
            ui.switch(&mut app.log_ui.follow, "自动滚动").aria_label("自动滚动");
        });

        let mut shown: Vec<&LogLine> = app
            .core
            .logs
            .iter()
            .filter(|line| {
                level.accepts(line.level)
                    && (query.is_empty() || line.lower.contains(&query))
            })
            .collect();
        if reverse {
            shown.reverse();
        }

        if shown.is_empty() {
            ui.empty("暂无日志")
                .icon(IconName::Terminal)
                .description("内核运行时的路由与连接输出会显示在这里。");
            return;
        }

        let follow = app.log_ui.follow && !reverse;
        let card = Style::column()
            .fill()
            .rounded(t.radius_lg + 2.0)
            .bg(widgets::soft_bg(&t))
            .overflow_hidden();
        ui.container(card).children(|ui| {
            let list = ui.list(shown.len()).row_height(26.0).fill();
            let list = if follow { list.stick_to_end() } else { list };
            let list = list.row_key(|row| shown[row].seq);
            list.show(|ui, i| {
                let line = shown[i];
                let level_color = match line.level {
                    LogLevel::Error => t.danger,
                    LogLevel::Warning => t.warning,
                    LogLevel::Info => t.accent,
                    LogLevel::Debug => t.muted_foreground,
                };
                ui.row()
                    .fill()
                    .px(12.0)
                    .gap(10.0)
                    .items_center()
                    .hover(|s| s.bg(t.muted.alpha(0.6)))
                    .children(|ui| {
                        ui.text(&line.time)
                            .text_sm()
                            .mono()
                            .muted()
                            .tabular_nums(true)
                            .w(64.0);
                        ui.text(line.level.label())
                            .text_sm()
                            .mono()
                            .font_medium()
                            .text_color(level_color)
                            .w(44.0);
                        ui.text(&line.message).text_sm().truncate();
                    });
            });
        });
    });

    if open_dir && let Err(e) = crate::winutil::open_dir(&crate::logfile::log_dir()) {
        app.notify_error(e);
    }
}
