use cpui::{IconName, SortDirection, TableColumn, Ui};

use crate::app::Rstar;
use crate::model::fmt_ago;
use crate::widgets;

pub fn show(app: &mut Rstar, ui: &mut Ui<'_>) {
    ui.column().fill().p(24.0).gap(14.0).children(|ui| {
        widgets::page_header(
            ui,
            "规则",
            &format!("共 {} 条规则，按顺序匹配", app.core.rules.len()),
            |ui| {
                if ui
                    .button("更新")
                    .icon(IconName::Refresh)
                    .outline()
                    .clicked()
                {
                    app.core.reload();
                }
            },
        );

        ui.row().w_fill().items_center().gap(10.0).children(|ui| {
            ui.text_input(&mut app.rule_ui.query)
                .icon(IconName::Search)
                .clearable()
                .w(320.0);
            ui.spacer();
        });

        let query = app.rule_ui.query.trim().to_lowercase();
        let key = (app.core.rules_version, query, app.rule_ui.sort);
        if app.rule_ui.cache_key.as_ref() != Some(&key) {
            let mut shown: Vec<usize> = (0..app.core.rules.len())
                .filter(|&i| {
                    if key.1.is_empty() {
                        return true;
                    }
                    let rule = &app.core.rules[i];
                    rule.kind.to_lowercase().contains(&key.1)
                        || rule.payload.to_lowercase().contains(&key.1)
                        || rule.target.to_lowercase().contains(&key.1)
                })
                .collect();
            if let Some(sort) = key.2 {
                shown.sort_by(|&a, &b| {
                    let (ra, rb) = (&app.core.rules[a], &app.core.rules[b]);
                    let ord = match sort.column {
                        1 => ra.kind.cmp(&rb.kind),
                        _ => ra.target.cmp(&rb.target),
                    };
                    if sort.direction == SortDirection::Descending {
                        ord.reverse()
                    } else {
                        ord
                    }
                });
            }
            app.rule_ui.shown = shown;
            app.rule_ui.cache_key = Some(key);
        }

        if app.rule_ui.shown.is_empty() {
            if app.core.rules.is_empty() {
                ui.empty("暂无规则")
                    .icon(IconName::ListOrdered)
                    .description("配置文件中的规则会显示在这里。");
            } else {
                ui.empty("没有匹配的规则")
                    .icon(IconName::Search)
                    .description("换个关键词试试，或者清空搜索框。");
            }
            return;
        }

        let columns = [
            TableColumn::new("#").w(48.0),
            TableColumn::new("类型").w(150.0).sortable(),
            TableColumn::new("内容").w_fill(),
            TableColumn::new("目标").w(140.0).sortable(),
        ];

        let t = ui.theme();
        let providers = &app.core.rule_providers;
        let mut selected = app.rule_ui.selected;
        let shown = std::mem::take(&mut app.rule_ui.shown);
        let response = ui
            .table(&columns, shown.len())
            .h_fill()
            .row_height(34.0)
            .selected(&mut selected)
            .sort(&mut app.rule_ui.sort)
            .show(|row, i| {
                let idx = shown[i];
                let rule = &app.core.rules[idx];
                row.text(format!("#{}", idx + 1)).text_sm().mono().muted();
                row.text(&rule.kind).text_sm().mono();
                row.cell(|ui| {
                    ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                        ui.text(&rule.payload).text_sm().mono().truncate();
                        if rule.kind == "RULE-SET"
                            && let Some(provider) =
                                providers.iter().find(|p| p.name == rule.payload)
                        {
                            let updated = if provider.updated_secs == 0 {
                                "从未更新".to_string()
                            } else {
                                format!("更新于 {}", fmt_ago(provider.updated_secs))
                            };
                            ui.text(updated).text_sm().muted();
                        }
                    });
                });
                row.cell(|ui| {
                    let color = match rule.target.as_str() {
                        "REJECT" => t.danger,
                        "DIRECT" => t.muted_foreground,
                        _ => t.foreground,
                    };
                    ui.text(&rule.target).text_sm().text_color(color);
                });
            });
        app.rule_ui.selected = if response.sort_changed() { None } else { selected };
        app.rule_ui.shown = shown;
    });
}
