use std::time::Instant;

use cpui::{IconName, Ui};

use crate::app::Rstar;
use crate::mock::{GroupKind, LogLevel};
use crate::widgets;

fn group_icon(kind: GroupKind) -> IconName {
    match kind {
        GroupKind::Selector => IconName::Layers,
        GroupKind::UrlTest => IconName::Zap,
        GroupKind::Fallback => IconName::ShieldCheck,
        GroupKind::Smart => IconName::Sparkle,
    }
}

pub fn show(app: &mut Rstar, ui: &mut Ui<'_>) {
    let now = Instant::now();
    let any_testing = app.demo.any_testing(now);
    let query = app.proxy_ui.query.trim().to_lowercase();
    let searching = !query.is_empty();
    let t = ui.theme();
    let accent_line = app.accent_line(&t);
    let mut test_group: Option<usize> = None;
    let mut picked: Option<(usize, usize)> = None;
    let mut toggle_group: Option<usize> = None;
    let mut test_all = false;

    ui.scroll().fill().children(|ui| {
        ui.column().w_fill().p(24.0).gap(14.0).children(|ui| {
            widgets::page_header(
                ui,
                "代理",
                "选择代理策略与节点，延迟数据为演示值",
                |ui| {
                    if ui
                        .button("测速全部")
                        .icon(IconName::Refresh)
                        .ghost()
                        .loading(any_testing)
                        .clicked()
                    {
                        test_all = true;
                    }
                },
            );

            ui.text_input(&mut app.proxy_ui.query)
                .placeholder("搜索节点或分组")
                .icon(IconName::Search)
                .clearable()
                .w(320.0);

            let mut shown_any = false;
            for (gi, group) in app.demo.groups.iter().enumerate() {
                let group_matches =
                    !query.is_empty() && group.name.to_lowercase().contains(&query);
                let matches: Vec<usize> = group
                    .nodes
                    .iter()
                    .enumerate()
                    .filter(|(_, node)| {
                        query.is_empty()
                            || group_matches
                            || node.name.to_lowercase().contains(&query)
                            || node.proto.to_lowercase().contains(&query)
                    })
                    .map(|(i, _)| i)
                    .collect();
                if matches.is_empty() {
                    continue;
                }
                shown_any = true;
                let testing = group.testing(now);
                let current = group.current();
                let current_label = if testing {
                    "测速中…".to_string()
                } else {
                    format!(
                        "当前 {} · {}",
                        current.name,
                        current
                            .delay
                            .map(|d| format!("{d} ms"))
                            .unwrap_or_else(|| "超时".into())
                    )
                };

                let open = searching || app.proxy_ui.expanded.contains(group.name.as_str());

                ui.key(group.name.as_str(), |ui| {
                    widgets::card_flat(ui, None, |ui| {
                        ui.row()
                            .w_fill()
                            .items_center()
                            .gap(8.0)
                            .children(|ui| {
                                if !searching {
                                    let chevron = if open {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    };
                                    if ui
                                        .button("")
                                        .icon(chevron)
                                        .icon_only()
                                        .ghost()
                                        .small()
                                        .tooltip(if open { "折叠分组" } else { "展开分组" })
                                        .clicked()
                                    {
                                        toggle_group = Some(gi);
                                    }
                                }
                                ui.icon(group_icon(group.kind))
                                    .size(16.0)
                                    .text_color(accent_line);
                                ui.text(&group.name).font_semibold().text_size(15.0);
                                ui.badge(group.kind.label());
                                ui.spacer();
                                ui.text(current_label)
                                    .text_sm()
                                    .muted()
                                    .truncate();
                                if ui
                                    .button("测速")
                                    .icon(IconName::Refresh)
                                    .small()
                                    .ghost()
                                    .loading(testing)
                                    .clicked()
                                {
                                    test_group = Some(gi);
                                }
                            });
                        if open {
                            ui.grid(228.0).w_fill().gap(8.0).children(|ui| {
                                for &ni in &matches {
                                    let node = &group.nodes[ni];
                                    let tile = ui.add(widgets::NodeTile {
                                        name: &node.name,
                                        proto: node.proto,
                                        delay: node.delay,
                                        selected: group.selected == ni,
                                        testing,
                                    });
                                    if tile.clicked() {
                                        picked = Some((gi, ni));
                                    }
                                }
                            });
                        }
                    });
                });
            }

            if !shown_any {
                ui.empty("没有匹配的节点")
                    .icon(IconName::Search)
                    .description("换个关键词试试，或清空搜索框查看全部分组。");
            }
        });
    });

    if test_all {
        app.demo.test_all(now);
        app.demo
            .push_log(LogLevel::Info, "delay test started for all groups");
        ui.toast("已开始测速全部节点（演示）");
    }
    if let Some(gi) = toggle_group {
        let name = app.demo.groups[gi].name.clone();
        if !app.proxy_ui.expanded.remove(&name) {
            app.proxy_ui.expanded.insert(name);
        }
    }
    if let Some(gi) = test_group {
        app.demo.test_group(gi, now);
    }
    if let Some((gi, ni)) = picked {
        let name = app.demo.groups[gi].nodes[ni].name.clone();
        let group_name = app.demo.groups[gi].name.clone();
        app.demo.groups[gi].selected = ni;
        app.demo
            .push_log(LogLevel::Info, format!("proxy \"{group_name}\" selected {name}"));
        ui.toast(format!("已切换到「{name}」"));
    }
}
