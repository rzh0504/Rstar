use cpui::{IconName, SortDirection, TableColumn, Ui};

use crate::app::Rstar;
use crate::model::fmt_ago;
use crate::widgets;

pub fn show(app: &mut Rstar, ui: &mut Ui<'_>) {
    let rule_set_count = app
        .core
        .rules
        .iter()
        .filter(|rule| rule.kind == "RULE-SET")
        .count();
    ui.column().fill().p(24.0).gap(14.0).children(|ui| {
        widgets::page_header(
            ui,
            "规则",
            &format!("共 {rule_set_count} 条规则集，按顺序匹配"),
            |ui| {
                if ui
                    .button("更新全部")
                    .icon(IconName::Refresh)
                    .loading(app.core.updating_rules)
                    .disabled(
                        !app.core.status.running || rule_set_count == 0 || app.core.updating_rules,
                    )
                    .tooltip("更新所有引用的远程和本地文件规则集")
                    .clicked()
                    && let Err(message) = app.core.update_rule_providers()
                {
                    app.notify_error(message);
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
                    let rule = &app.core.rules[i];
                    if rule.kind != "RULE-SET" {
                        return false;
                    }
                    if key.1.is_empty() {
                        return true;
                    }
                    rule.payload.to_lowercase().contains(&key.1)
                        || rule.target.to_lowercase().contains(&key.1)
                })
                .collect();
            if let Some(sort) = key.2 {
                shown.sort_by(|&a, &b| {
                    let (ra, rb) = (&app.core.rules[a], &app.core.rules[b]);
                    let ord = match sort.column {
                        0 => ra.kind.cmp(&rb.kind),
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
            if rule_set_count == 0 {
                ui.empty("暂无规则集")
                    .icon(IconName::ListOrdered)
                    .description("配置文件中的 RULE-SET 规则集会显示在这里。");
            } else {
                ui.empty("没有匹配的规则")
                    .icon(IconName::Search)
                    .description("换个关键词试试，或者清空搜索框。");
            }
            return;
        }

        let columns = [
            TableColumn::new("类型").w(150.0).sortable(),
            TableColumn::new("内容").w_fill(),
            TableColumn::new("目标").w(140.0).sortable(),
            TableColumn::new("更新时间").w(130.0),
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
                let rule = &app.core.rules[shown[i]];
                row.text(&rule.kind).text_sm().mono();
                row.text(&rule.payload).text_sm().mono();
                row.cell(|ui| {
                    let color = match rule.target.as_str() {
                        "REJECT" => t.danger,
                        "DIRECT" => t.muted_foreground,
                        _ => t.foreground,
                    };
                    ui.text(&rule.target).text_sm().text_color(color);
                });
                row.cell(|ui| {
                    let provider = (rule.kind == "RULE-SET")
                        .then(|| providers.iter().find(|p| p.name == rule.payload))
                        .flatten();
                    if let Some(provider) = provider {
                        ui.text(fmt_ago(provider.updated_secs)).text_sm().muted();
                    }
                });
            });
        app.rule_ui.selected = if response.sort_changed() { None } else { selected };
        app.rule_ui.shown = shown;
    });
}
