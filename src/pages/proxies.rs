use cpui::{Color, IconName, Motion, Rect, Style, Ui};

use crate::app::{ProxySort, Rstar};
use crate::model::{Delay, GroupKind, Mode, ProxyGroup};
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

fn current_label(group: &ProxyGroup, testing: bool) -> String {
    if testing {
        "测速中…".to_string()
    } else if group.kind == GroupKind::Selector {
        group
            .current()
            .map(|current| format!("当前 {}", current.name))
            .unwrap_or_default()
    } else if group.kind == GroupKind::UrlTest && !group.fixed.is_empty() {
        format!("当前 {}", group.fixed)
    } else {
        String::new()
    }
}

struct GroupGeom {
    gi: usize,
    header: Rect,
    card: Rect,
}

struct HeaderParams<'a> {
    group: &'a ProxyGroup,
    open: bool,
    testing: bool,
    accent: Color,
}

fn group_header(
    ui: &mut Ui<'_>,
    gi: usize,
    params: &HeaderParams<'_>,
    toggle_group: &mut Option<usize>,
    test_group: &mut Option<String>,
) -> cpui::Response {
    let group = params.group;
    let label = current_label(group, params.testing);
    let (_, response) = ui
        .row()
        .w_fill()
        .items_center()
        .gap(8.0)
        .children_with_response(|ui| {
            let chevron = if params.open {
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
                .tooltip(if params.open {
                    "折叠分组"
                } else {
                    "展开分组"
                })
                .clicked()
            {
                *toggle_group = Some(gi);
            }
            ui.icon(group_icon(group.kind))
                .size(16.0)
                .text_color(params.accent);
            ui.text(&group.name).font_semibold().text_size(15.0);
            ui.badge(group.kind.label());
            ui.spacer();
            if !label.is_empty() {
                ui.text(&label).text_sm().muted().truncate();
            }
            if ui
                .button("测速")
                .icon(IconName::Refresh)
                .small()
                .ghost()
                .loading(params.testing)
                .clicked()
            {
                *test_group = Some(group.name.clone());
            }
        });
    response
}

pub fn show(app: &mut Rstar, ui: &mut Ui<'_>) {
    let any_testing = !app.core.testing.is_empty();
    let t = ui.theme();
    let accent_line = app.accent_line(&t);
    let mode = app.core.status.mode;
    if app.proxy_ui.mode_seen != Some(mode) {
        app.proxy_ui.mode_seen = Some(mode);
        if mode == Mode::Global {
            app.proxy_ui.expanded.insert("GLOBAL".to_string());
            if let Some(global) = app.core.groups.iter().find(|group| group.name == "GLOBAL")
                && let Some(current) = global.current()
                && current.proto == "分组"
            {
                app.proxy_ui.expanded.insert(current.name.clone());
            }
        }
    }
    let global_idx = app.core.groups.iter().position(|group| group.name == "GLOBAL");
    let display_groups: Vec<usize> = if mode == Mode::Global {
        if let Some(global_idx) = global_idx {
            let mut list = vec![global_idx];
            if let Some(current) = app.core.groups[global_idx].current()
                && current.proto == "分组"
                && let Some(sub_idx) = app
                    .core
                    .groups
                    .iter()
                    .position(|group| group.name == current.name && group.name != "GLOBAL")
            {
                list.push(sub_idx);
            }
            list
        } else {
            app.core
                .groups
                .iter()
                .enumerate()
                .filter(|(_, group)| group.name != "GLOBAL")
                .map(|(i, _)| i)
                .collect()
        }
    } else {
        let mut list: Vec<usize> = app
            .core
            .groups
            .iter()
            .enumerate()
            .filter(|(_, group)| group.name != "GLOBAL")
            .map(|(i, _)| i)
            .collect();
        if list.is_empty()
            && let Some(global_idx) = global_idx
        {
            list.push(global_idx);
        }
        list
    };

    let mut test_group: Option<String> = None;
    let mut picked: Option<(usize, usize)> = None;
    let mut toggle_group: Option<usize> = None;
    let mut test_all = false;
    let mut geoms: Vec<GroupGeom> = Vec::new();

    ui.stack().fill().overflow_hidden().children(|ui| {
        let (_, scroll_resp) = ui.scroll().fill().children_with_response(|ui| {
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

                ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                    let mut sort_pick = app.settings.proxy_sort;
                    let sort_changed = ui
                        .segmented(&mut sort_pick)
                        .small()
                        .aria_label("排序方式")
                        .children(|group| {
                            group.item(ProxySort::Default, "默认");
                            group.item(ProxySort::Delay, "延迟");
                            group.item(ProxySort::Name, "名称");
                        });
                    if sort_changed {
                        app.settings.proxy_sort = sort_pick;
                    }
                    ui.spacer();
                });

                let sort = app.settings.proxy_sort;
                let mut shown_any = false;
                for &gi in &display_groups {
                    let group = &app.core.groups[gi];
                    let mut matches: Vec<usize> = (0..group.nodes.len()).collect();
                    match sort {
                        ProxySort::Default => {}
                        ProxySort::Delay => {
                            matches.sort_by_key(|&ni| delay_rank(group.nodes[ni].delay));
                        }
                        ProxySort::Name => {
                            matches.sort_by_cached_key(|&ni| {
                                group.nodes[ni].name.to_lowercase()
                            });
                        }
                    }
                    if matches.is_empty() {
                        continue;
                    }
                    shown_any = true;
                    let testing = app.core.testing.contains(&group.name);
                    let fixable = group.kind == GroupKind::UrlTest;
                    let selectable = group.kind == GroupKind::Selector || fixable;
                    let open = app.proxy_ui.expanded.contains(group.name.as_str());
                    let reveal_motion = Motion::new(0.18).cubic_bezier(0.2, 0.0, 0.0, 1.0);
                    let reveal = ui.animate_with(
                        ("group-reveal", group.name.as_str()),
                        if open { 1.0 } else { 0.0 },
                        reveal_motion,
                    );

                    let mut header_rect: Option<Rect> = None;
                    let card = ui.key(group.name.as_str(), |ui| {
                        widgets::card_flat(ui, None, |ui| {
                            let header = group_header(
                                ui,
                                gi,
                                &HeaderParams {
                                    group,
                                    open,
                                    testing,
                                    accent: accent_line,
                                },
                                &mut toggle_group,
                                &mut test_group,
                            );
                            header_rect = Some(header.rect());
                            if open {
                                let grid = Style::column()
                                    .w_fill()
                                    .opacity(reveal)
                                    .offset(0.0, (1.0 - reveal) * 6.0);
                                ui.container(grid).children(|ui| {
                                    ui.grid(228.0).w_fill().gap(8.0).children(|ui| {
                                        for &ni in &matches {
                                            let node = &group.nodes[ni];
                                            let selected = selectable
                                                && match group.kind {
                                                    GroupKind::Selector => group.selected == ni,
                                                    GroupKind::UrlTest => {
                                                        !group.fixed.is_empty()
                                                            && group.fixed == node.name
                                                    }
                                                    _ => false,
                                                };
                                            let tile = ui.add(widgets::NodeTile {
                                                name: &node.name,
                                                proto: &node.proto,
                                                tags: &node.tags,
                                                delay: node.delay,
                                                selected,
                                                pinned: fixable && group.fixed == node.name,
                                                testing: app
                                                    .core
                                                    .testing_nodes
                                                    .contains(&node.name),
                                                selectable,
                                            });
                                            let tile = if group.kind == GroupKind::Selector {
                                                tile
                                            } else if fixable {
                                                if group.fixed == node.name {
                                                    tile.tooltip("点击取消固定")
                                                } else {
                                                    tile.tooltip("点击固定节点")
                                                }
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
                        })
                    });
                    let card_rect = card.rect();
                    if let Some(header) = header_rect
                        && header.h > 0.0
                        && card_rect.h > 0.0
                    {
                        geoms.push(GroupGeom {
                            gi,
                            header,
                            card: card_rect,
                        });
                    }
                }

                if !shown_any {
                    if app.core.groups.is_empty() {
                        ui.empty("还没有代理组")
                            .icon(IconName::Layers)
                            .description("导入包含 proxy-groups 的订阅，或在配置文件中定义代理组。");
                    } else {
                        ui.empty("没有可显示的代理组")
                            .icon(IconName::Layers)
                            .description("当前代理模式下没有可显示的代理分组。");
                    }
                }
            });
        });

        let area = scroll_resp.rect();
        let viewport = ui.scroll_viewport(&scroll_resp).unwrap_or(area);
        if area.w > 0.0 && viewport.h > 0.0 {
            let sticky = geoms.iter().rposition(|geom| {
                geom.header.h > 0.0
                    && geom.header.y < viewport.y - 0.5
                    && geom.card.y + geom.card.h > viewport.y + 0.5
            });
            if let Some(pos) = sticky {
                let geom = &geoms[pos];
                let pad = t.spacing * 2.0;
                let bar_h = geom.header.h + pad * 2.0;
                let next_y = geoms[pos + 1..]
                    .iter()
                    .find(|next| next.header.h > 0.0 && next.header.y > viewport.y)
                    .map(|next| next.header.y);
                let pinned_y = next_y.map_or(viewport.y, |y| (y - bar_h).min(viewport.y));
                if pinned_y + bar_h > viewport.y + 0.5
                    && let Some(group) = app.core.groups.get(geom.gi)
                {
                    let testing = app.core.testing.contains(&group.name);
                    let open = app.proxy_ui.expanded.contains(group.name.as_str());
                    let left = geom.card.x - area.x;
                    let top = pinned_y - area.y;
                    let style = Style::column()
                        .w(geom.card.w)
                        .absolute()
                        .left(left)
                        .top(top)
                        .p(pad)
                        .bg(widgets::soft_bg(&t))
                        .rounded(t.radius_lg + 2.0);
                    ui.container(style).children_with_response(|ui| {
                        group_header(
                            ui,
                            geom.gi,
                            &HeaderParams {
                                group,
                                open,
                                testing,
                                accent: accent_line,
                            },
                            &mut toggle_group,
                            &mut test_group,
                        );
                    });
                }
            }
        }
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
        let (name, is_group) = {
            let node = &app.core.groups[gi].nodes[ni];
            (node.name.clone(), node.proto == "分组")
        };
        let group_name = app.core.groups[gi].name.clone();
        let kind = app.core.groups[gi].kind;
        let mode = app.core.status.mode;
        let mut follow = false;
        match kind {
            GroupKind::Selector => {
                app.core.groups[gi].selected = ni;
                app.core.select_proxy(&group_name, &name);
                follow = true;
                if group_name == "GLOBAL" && is_group {
                    app.proxy_ui.expanded.insert(name.clone());
                }
            }
            GroupKind::UrlTest => {
                if app.core.groups[gi].fixed == name {
                    app.core.groups[gi].fixed.clear();
                    app.core.unfix_proxy(&group_name);
                } else {
                    app.core.groups[gi].fixed = name.clone();
                    app.core.select_proxy(&group_name, &name);
                    follow = true;
                }
            }
            _ => {}
        }
        if follow
            && app.settings.auto_switch_group
            && mode == Mode::Rule
            && group_name != "GLOBAL"
            && !app.core.rules.is_empty()
            && let Some(parent) = app.core.parent_selector_for(&group_name)
        {
            let already = app
                .core
                .groups
                .iter()
                .find(|group| group.name == parent)
                .and_then(|group| group.current())
                .is_some_and(|current| current.name == group_name);
            if !already && !app.core.rules_reach_group(&group_name) {
                if let Some(parent_group) =
                    app.core.groups.iter_mut().find(|group| group.name == parent)
                    && let Some(pos) = parent_group
                        .nodes
                        .iter()
                        .position(|node| node.name == group_name)
                {
                    parent_group.selected = pos;
                }
                app.core.select_proxy(&parent, &group_name);
            }
        }
    }
}
