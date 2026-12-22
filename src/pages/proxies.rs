use std::collections::BTreeSet;

use cpui::{Color, IconName, Motion, Rect, Style, Ui};

use crate::app::{ProxySort, Rstar};
use crate::model::{Delay, GroupKind, ProxyGroup};
use crate::widgets;

const DELAY_FILTERS: [(u32, &str); 4] = [
    (0, "全部延迟"),
    (250, "< 250 ms"),
    (500, "< 500 ms"),
    (1000, "< 1000 ms"),
];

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
    filtering: bool,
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
            if !params.filtering {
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

    let mut proto_set = BTreeSet::new();
    for group in &app.core.groups {
        for node in &group.nodes {
            proto_set.insert(node.proto.clone());
        }
    }
    let mut proto_options: Vec<(String, String)> = vec![(String::new(), "全部协议".to_string())];
    for proto in proto_set {
        proto_options.push((proto.clone(), proto));
    }
    if !app.proxy_ui.proto.is_empty()
        && !proto_options
            .iter()
            .any(|(value, _)| value.eq_ignore_ascii_case(&app.proxy_ui.proto))
    {
        app.proxy_ui.proto.clear();
    }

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
                    ui.text_input(&mut app.proxy_ui.query)
                        .placeholder("搜索节点或分组")
                        .icon(IconName::Search)
                        .clearable()
                        .w(220.0);
                    let mut sort_pick = app.proxy_ui.sort;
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
                        app.proxy_ui.sort = sort_pick;
                    }
                    ui.combobox(&mut app.proxy_ui.proto, &proto_options)
                        .small()
                        .w(112.0)
                        .aria_label("协议筛选");
                    ui.combobox(&mut app.proxy_ui.delay_limit, &DELAY_FILTERS)
                        .small()
                        .w(122.0)
                        .aria_label("延迟筛选");
                    ui.spacer();
                });

                let query = app.proxy_ui.query.trim().to_lowercase();
                let proto_filter = app.proxy_ui.proto.to_lowercase();
                let delay_limit = app.proxy_ui.delay_limit;
                let sort = app.proxy_ui.sort;
                let filtering = !query.is_empty() || !proto_filter.is_empty() || delay_limit != 0;

                let mut shown_any = false;
                for (gi, group) in app.core.groups.iter().enumerate() {
                    let group_matches =
                        !query.is_empty() && group.name.to_lowercase().contains(&query);
                    let mut matches: Vec<usize> = group
                        .nodes
                        .iter()
                        .enumerate()
                        .filter(|(_, node)| {
                            let text_ok = query.is_empty()
                                || group_matches
                                || node.name.to_lowercase().contains(&query)
                                || node.proto.to_lowercase().contains(&query);
                            let proto_ok = proto_filter.is_empty()
                                || node.proto.to_lowercase() == proto_filter;
                            let delay_ok = delay_limit == 0
                                || matches!(node.delay, Delay::Ms(ms) if ms < delay_limit);
                            text_ok && proto_ok && delay_ok
                        })
                        .map(|(i, _)| i)
                        .collect();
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
                    let selectable = group.kind == GroupKind::Selector;
                    let open =
                        filtering || app.proxy_ui.expanded.contains(group.name.as_str());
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
                                    filtering,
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
                                            let tile = ui.add(widgets::NodeTile {
                                                name: &node.name,
                                                proto: &node.proto,
                                                delay: node.delay,
                                                selected: selectable && group.selected == ni,
                                                testing: app
                                                    .core
                                                    .testing_nodes
                                                    .contains(&node.name),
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
                        ui.empty("没有匹配的节点")
                            .icon(IconName::Search)
                            .description("换个关键词或筛选条件试试，或清空筛选查看全部分组。");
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
                    let filtering = !app.proxy_ui.query.trim().is_empty()
                        || !app.proxy_ui.proto.is_empty()
                        || app.proxy_ui.delay_limit != 0;
                    let testing = app.core.testing.contains(&group.name);
                    let open = filtering || app.proxy_ui.expanded.contains(group.name.as_str());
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
                                filtering,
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
        let name = app.core.groups[gi].nodes[ni].name.clone();
        let group_name = app.core.groups[gi].name.clone();
        app.core.groups[gi].selected = ni;
        app.core.select_proxy(&group_name, &name);
    }
}
