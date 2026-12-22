use cpui::{IconName, Motion, Style, Ui};

use crate::app::Rstar;
use crate::model::{Delay, GroupKind};
use crate::widgets;

fn delay_rank(delay: Delay) -> (u8, u32) {
    match delay {
        Delay::Ms(ms) => (0, ms),
        Delay::Untested => (1, 0),
        Delay::Timeout => (2, 0),
    }
}

fn group_icon(kind: GroupKind) -> IconName {
    match kind {
        GroupKind::Selector => IconName::Layers,
        GroupKind::UrlTest => IconName::Zap,
        GroupKind::Fallback => IconName::ShieldCheck,
        GroupKind::LoadBalance => IconName::ArrowLeftRight,
        GroupKind::Smart => IconName::Sparkle,
        GroupKind::Other => IconName::Layers,
    }
}

pub fn show(app: &mut Rstar, ui: &mut Ui<'_>) {
    let any_testing = !app.core.testing.is_empty();
    let query = app.proxy_ui.query.trim().to_lowercase();
    let searching = !query.is_empty();
    let t = ui.theme();
    let accent_line = app.accent_line(&t);
    let mut test_group: Option<String> = None;
    let mut picked: Option<(usize, usize)> = None;
    let mut toggle_group: Option<usize> = None;
    let mut test_all = false;

    ui.scroll().fill().children(|ui| {
        ui.column().w_fill().p(24.0).gap(14.0).children(|ui| {
            widgets::page_header(
                ui,
                "代理",
                "选择代理策略与节点，延迟数据来自实时测速",
                |ui| {
                    if ui
                        .button("测速全部")
                        .icon(IconName::Refresh)
                        .ghost()
                        .loading(any_testing)
                        .disabled(app.core.groups.is_empty())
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
            for (gi, group) in app.core.groups.iter().enumerate() {
                let group_matches =
                    !query.is_empty() && group.name.to_lowercase().contains(&query);
                let mut matches: Vec<usize> = group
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
                matches.sort_by_key(|&ni| delay_rank(group.nodes[ni].delay));
                if matches.is_empty() {
                    continue;
                }
                shown_any = true;
                let testing = app.core.testing.contains(&group.name);
                let selectable = group.kind == GroupKind::Selector;
                let current_label = if testing {
                    "测速中…".to_string()
                } else if selectable {
                    group
                        .current()
                        .map(|current| format!("当前 {}", current.name))
                        .unwrap_or_default()
                } else {
                    String::new()
                };

                let open = searching || app.proxy_ui.expanded.contains(group.name.as_str());
                let reveal_motion = Motion::new(0.18).cubic_bezier(0.2, 0.0, 0.0, 1.0);
                let reveal = ui.animate_with(
                    ("group-reveal", group.name.as_str()),
                    if open { 1.0 } else { 0.0 },
                    reveal_motion,
                );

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
                                if !current_label.is_empty() {
                                    ui.text(&current_label)
                                        .text_sm()
                                        .muted()
                                        .truncate();
                                }
                                if ui
                                    .button("测速")
                                    .icon(IconName::Refresh)
                                    .small()
                                    .ghost()
                                    .loading(testing)
                                    .clicked()
                                {
                                    test_group = Some(group.name.clone());
                                }
                            });
                        if open {
                            let grid = Style::column()
                                .w_fill()
                                .opacity(reveal)
                                .offset(0.0, (1.0 - reveal) * 6.0);
                            ui.container(grid).children(|ui| {
                                ui.grid(228.0).w_fill().gap(8.0).children(|ui| {
                                    for &ni in &matches {
                                        let node = &group.nodes[ni];
                                        let tile = ui.add(widgets::NodeTile {
                                            name: &node.name,
                                            proto: &node.proto,
                                            delay: node.delay,
                                            selected: selectable && group.selected == ni,
                                            testing: app.core.testing_nodes.contains(&node.name),
                                            selectable,
                                        });
                                        let tile = if selectable {
                                            tile
                                        } else {
                                            tile.tooltip("自动策略组由内核自动选择节点")
                                        };
                                        if tile.clicked() && selectable {
                                            picked = Some((gi, ni));
                                        }
                                    }
                                });
                            });
                        }
                    });
                });
            }

            if !shown_any {
                if app.core.groups.is_empty() {
                    ui.empty("还没有代理组")
                        .icon(IconName::Layers)
                        .description("导入包含 proxy-groups 的订阅，或在配置文件中定义代理组。");
                } else {
                    ui.empty("没有匹配的节点")
                        .icon(IconName::Search)
                        .description("换个关键词试试，或清空搜索框查看全部分组。");
                }
            }
        });
    });

    if test_all {
        app.core.test_all();
    }
    if let Some(gi) = toggle_group {
        let name = app.core.groups[gi].name.clone();
        if !app.proxy_ui.expanded.remove(&name) {
            app.proxy_ui.expanded.insert(name);
        }
    }
    if let Some(group) = test_group {
        app.core.test_group(&group);
    }
    if let Some((gi, ni)) = picked {
        let name = app.core.groups[gi].nodes[ni].name.clone();
        let group_name = app.core.groups[gi].name.clone();
        app.core.groups[gi].selected = ni;
        app.core.select_proxy(&group_name, &name);
    }
}
