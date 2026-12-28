use std::collections::HashSet;

use cpui::{Bitmap, Color, CursorIcon, IconName, Motion, Rect, Style, Ui};

use crate::app::{ProxySort, Rstar};
use crate::model::{Delay, GroupKind, Mode, ProxyGroup, ProxyNode};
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

fn resolved_delay(
    groups: &[ProxyGroup],
    node: &ProxyNode,
    testing_nodes: &HashSet<String>,
    depth: u8,
) -> (Delay, bool) {
    let own = (node.delay, testing_nodes.contains(&node.name));
    if node.proto != "分组" {
        return own;
    }
    group_delay(groups, &node.name, testing_nodes, depth).unwrap_or(own)
}

fn group_delay(
    groups: &[ProxyGroup],
    name: &str,
    testing_nodes: &HashSet<String>,
    depth: u8,
) -> Option<(Delay, bool)> {
    if depth > 8 {
        return None;
    }
    let group = groups.iter().find(|group| group.name == name)?;
    match group.kind {
        GroupKind::Selector | GroupKind::Fallback => {
            let member = group.current()?;
            Some(resolved_delay(groups, member, testing_nodes, depth + 1))
        }
        GroupKind::UrlTest => {
            let member = if group.fixed.is_empty() {
                group.current()?
            } else {
                group.nodes.iter().find(|node| node.name == group.fixed)?
            };
            Some(resolved_delay(groups, member, testing_nodes, depth + 1))
        }
        GroupKind::LoadBalance => {
            let mut total = 0u64;
            let mut measured = 0u64;
            let mut timeout = false;
            let mut testing = false;
            for member in &group.nodes {
                let (delay, member_testing) =
                    resolved_delay(groups, member, testing_nodes, depth + 1);
                testing |= member_testing;
                match delay {
                    Delay::Ms(ms) => {
                        total += u64::from(ms);
                        measured += 1;
                    }
                    Delay::Timeout => timeout = true,
                    Delay::Untested => {}
                }
            }
            let delay = match (total + measured / 2).checked_div(measured) {
                Some(avg) => Delay::Ms(avg as u32),
                None if timeout => Delay::Timeout,
                None => Delay::Untested,
            };
            Some((delay, testing))
        }
        _ => None,
    }
}

fn current_name(group: &ProxyGroup) -> Option<&str> {
    match group.kind {
        GroupKind::Selector | GroupKind::Fallback => {
            group.current().map(|current| current.name.as_str())
        }
        GroupKind::UrlTest => {
            if !group.fixed.is_empty() {
                Some(group.fixed.as_str())
            } else {
                group.current().map(|current| current.name.as_str())
            }
        }
        _ => None,
    }
}

fn current_index(group: &ProxyGroup) -> Option<usize> {
    match group.kind {
        GroupKind::Selector | GroupKind::Fallback => Some(group.selected),
        GroupKind::UrlTest => {
            if group.fixed.is_empty() {
                Some(group.selected)
            } else {
                group
                    .nodes
                    .iter()
                    .position(|node| node.name == group.fixed)
            }
        }
        _ => None,
    }
}

fn cycle_sort(sort: ProxySort) -> ProxySort {
    match sort {
        ProxySort::Default => ProxySort::Delay,
        ProxySort::Delay => ProxySort::Name,
        ProxySort::Name => ProxySort::Default,
    }
}

fn sort_tooltip(sort: ProxySort) -> &'static str {
    match sort {
        ProxySort::Default => "排序：默认顺序（点击切换）",
        ProxySort::Delay => "排序：按延迟（点击切换）",
        ProxySort::Name => "排序：按名称（点击切换）",
    }
}

struct GroupGeom {
    gi: usize,
    header: Rect,
    card: Rect,
}

#[derive(Default)]
struct HeaderEvents {
    toggle: Option<usize>,
    test: Option<String>,
    sort: Option<usize>,
    hide: Option<usize>,
    locate: Option<usize>,
}

struct HeaderParams<'a> {
    group: &'a ProxyGroup,
    icon: Option<&'a Bitmap>,
    open: bool,
    testing: bool,
    sort: ProxySort,
    hide_failed: bool,
    accent: Color,
}

fn group_header(
    ui: &mut Ui<'_>,
    gi: usize,
    params: &HeaderParams<'_>,
    events: &mut HeaderEvents,
) -> cpui::Response {
    let group = params.group;
    let current = current_name(group);
    let (_, response) = ui
        .row()
        .w_fill()
        .items_center()
        .gap(12.0)
        .children_with_response(|ui| {
            let icon_size = 40.0;
            if let Some(bitmap) = params.icon {
                ui.image(bitmap).size(icon_size, icon_size);
            } else {
                let plate = Style::row()
                    .w(icon_size)
                    .h(icon_size)
                    .items_center()
                    .justify_center();
                ui.container(plate).children(|ui| {
                    ui.icon(group_icon(group.kind))
                        .size(22.0)
                        .text_color(params.accent);
                });
            }
            ui.column().w_fill().gap(3.0).children(|ui| {
                ui.text(&group.name).font_semibold().text_size(15.0).truncate();
                if let Some(name) = current {
                    ui.text(name).text_sm().muted().truncate();
                }
            });
            ui.row().items_center().gap(6.0).children(|ui| {
                widgets::tag(ui, group.kind.label(), widgets::TagTone::Neutral);
                if ui
                    .button("")
                    .icon(IconName::MapPin)
                    .icon_only()
                    .ghost()
                    .disabled(current.is_none())
                    .tooltip("定位当前节点")
                    .clicked()
                {
                    events.locate = Some(gi);
                }
                if ui
                    .button("")
                    .icon(IconName::Zap)
                    .icon_only()
                    .ghost()
                    .tooltip("测速")
                    .loading(params.testing)
                    .clicked()
                {
                    events.test = Some(group.name.clone());
                }
                if ui
                    .button("")
                    .icon(IconName::Sort)
                    .icon_only()
                    .ghost()
                    .tooltip(sort_tooltip(params.sort))
                    .clicked()
                {
                    events.sort = Some(gi);
                }
                let hide_icon = if params.hide_failed {
                    IconName::EyeOff
                } else {
                    IconName::Eye
                };
                if ui
                    .button("")
                    .icon(hide_icon)
                    .icon_only()
                    .ghost()
                    .tooltip(if params.hide_failed {
                        "显示失效节点"
                    } else {
                        "隐藏失效节点"
                    })
                    .clicked()
                {
                    events.hide = Some(gi);
                }
                widgets::tag(ui, group.nodes.len(), widgets::TagTone::Neutral);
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
                    .tooltip(if params.open {
                        "折叠分组"
                    } else {
                        "展开分组"
                    })
                    .clicked()
                {
                    events.toggle = Some(gi);
                }
            });
        });
    if response.clicked() {
        events.toggle = Some(gi);
    }
    if response.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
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

    let mut events = HeaderEvents::default();
    let mut picked: Option<(usize, usize)> = None;
    let mut test_all = false;
    let mut geoms: Vec<GroupGeom> = Vec::new();
    let pending_locate = app.proxy_ui.locate_group.clone();
    let mut locate_rect: Option<Rect> = None;
    let default_sort = app.settings.proxy_sort;
    let icon_urls: Vec<String> = display_groups
        .iter()
        .filter_map(|&gi| app.core.groups.get(gi))
        .map(|group| group.icon.clone())
        .filter(|url| !url.is_empty())
        .collect();
    let proxy_port = app
        .core
        .status
        .running
        .then_some(app.core.status.mixed_port.min(u16::MAX as u32) as u16);
    app.group_icons.ensure(&icon_urls, &ui.waker(), proxy_port);
    for group in &app.core.groups {
        app.proxy_ui
            .group_sort
            .entry(group.name.clone())
            .or_insert(default_sort);
    }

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
                            .icon(IconName::Zap)
                            .loading(any_testing)
                            .disabled(app.core.groups.is_empty())
                            .clicked()
                        {
                            test_all = true;
                        }
                    },
                );

                let mut shown_any = false;
                for &gi in &display_groups {
                    let group = &app.core.groups[gi];
                    let icon = app.group_icons.bitmap(&group.icon);
                    if group.nodes.is_empty() {
                        continue;
                    }
                    let sort = app
                        .proxy_ui
                        .group_sort
                        .get(group.name.as_str())
                        .copied()
                        .unwrap_or(app.settings.proxy_sort);
                    let hide_failed = app.proxy_ui.hide_failed.contains(group.name.as_str());
                    let mut matches: Vec<usize> = (0..group.nodes.len())
                        .filter(|&ni| !hide_failed || group.nodes[ni].delay != Delay::Timeout)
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
                    let group_bg = widgets::group_surface(&t);
                    let card = ui.key(group.name.as_str(), |ui| {
                        widgets::card_flat(ui, Some(group_bg), |ui| {
                            let header = group_header(
                                ui,
                                gi,
                                &HeaderParams {
                                    group,
                                    icon,
                                    open,
                                    testing,
                                    sort,
                                    hide_failed,
                                    accent: accent_line,
                                },
                                &mut events,
                            );
                            header_rect = Some(header.rect());
                            if open {
                                let grid = Style::column()
                                    .w_fill()
                                    .opacity(reveal)
                                    .offset(0.0, (1.0 - reveal) * 6.0);
                                ui.container(grid).children(|ui| {
                                    if matches.is_empty() {
                                        ui.text("已隐藏全部失效节点").text_sm().muted();
                                    } else {
                                        ui.grid(228.0).w_fill().gap(8.0).children(|ui| {
                                            for &ni in &matches {
                                                let node = &group.nodes[ni];
                                                let (delay, testing) = resolved_delay(
                                                    &app.core.groups,
                                                    node,
                                                    &app.core.testing_nodes,
                                                    0,
                                                );
                                                let selected = selectable
                                                    && match group.kind {
                                                        GroupKind::Selector => {
                                                            group.selected == ni
                                                        }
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
                                                    delay,
                                                    selected,
                                                    pinned: fixable && group.fixed == node.name,
                                                    testing,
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
                                                let response = tile.response();
                                                if pending_locate.as_deref()
                                                    == Some(group.name.as_str())
                                                    && Some(ni) == current_index(group)
                                                    && response.rect().h > 0.0
                                                {
                                                    locate_rect = Some(response.rect());
                                                }
                                                if response.clicked() && selectable {
                                                    picked = Some((gi, ni));
                                                }
                                            }
                                        });
                                    }
                                });
                            }
                        })
                    });
                    let card_rect = card.rect();
                    if !open && card.clicked() {
                        events.toggle = Some(gi);
                    }
                    if !open && card.hovered() {
                        ui.set_cursor(CursorIcon::Pointer);
                    }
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
                    let sort = app
                        .proxy_ui
                        .group_sort
                        .get(group.name.as_str())
                        .copied()
                        .unwrap_or(app.settings.proxy_sort);
                    let hide_failed = app.proxy_ui.hide_failed.contains(group.name.as_str());
                    let icon = app.group_icons.bitmap(&group.icon);
                    let left = geom.card.x - area.x;
                    let top = pinned_y - area.y;
                    let radius = t.radius_lg + 2.0;
                    let style = Style::column()
                        .w(geom.card.w)
                        .absolute()
                        .left(left)
                        .top(top)
                        .p(pad)
                        .bg(widgets::group_surface(&t))
                        .rounded_tl(radius)
                        .rounded_tr(radius);
                    ui.container(style).children_with_response(|ui| {
                        group_header(
                            ui,
                            geom.gi,
                            &HeaderParams {
                                group,
                                icon,
                                open,
                                testing,
                                sort,
                                hide_failed,
                                accent: accent_line,
                            },
                            &mut events,
                        );
                    });
                    ui.container(
                        Style::row()
                            .w(geom.card.w)
                            .h(1.0)
                            .absolute()
                            .left(left)
                            .top(top + bar_h - 1.0)
                            .bg(t.border),
                    );
                }
            }
        }

        if let Some(name) = &pending_locate {
            if app.proxy_ui.locate_wait > 0 {
                app.proxy_ui.locate_wait -= 1;
                ui.request_repaint();
            } else {
                let current_offset = ui.scroll_offset(&scroll_resp);
                let target = if let Some(rect) = locate_rect.filter(|rect| rect.h > 0.0) {
                    let center = (viewport.h - rect.h) / 2.0;
                    Some(current_offset + (rect.y - viewport.y) - center)
                } else {
                    geoms
                        .iter()
                        .find(|geom| {
                            app.core
                                .groups
                                .get(geom.gi)
                                .is_some_and(|group| group.name == *name)
                        })
                        .map(|geom| current_offset + (geom.card.y - viewport.y) - 8.0)
                };
                if let Some(target) = target {
                    ui.set_scroll_offset(&scroll_resp, target.max(0.0));
                }
                app.proxy_ui.locate_group = None;
                ui.request_repaint();
            }
        }
    });

    if test_all {
        app.core.test_all();
    }
    if let Some(gi) = events.toggle {
        let name = app.core.groups[gi].name.clone();
        if !app.proxy_ui.expanded.remove(&name) {
            app.proxy_ui.expanded.insert(name);
        }
    }
    if let Some(group) = events.test {
        app.core.test_group(&group);
    }
    if let Some(gi) = events.sort {
        let name = app.core.groups[gi].name.clone();
        let current = app
            .proxy_ui
            .group_sort
            .get(&name)
            .copied()
            .unwrap_or(app.settings.proxy_sort);
        let next = cycle_sort(current);
        app.proxy_ui.group_sort.insert(name.clone(), next);
        app.settings.proxy_sort = next;
        app.proxy_ui.expanded.insert(name);
    }
    if let Some(gi) = events.hide {
        let name = app.core.groups[gi].name.clone();
        if !app.proxy_ui.hide_failed.remove(&name) {
            app.proxy_ui.hide_failed.insert(name.clone());
        }
        app.proxy_ui.expanded.insert(name);
    }
    if let Some(gi) = events.locate {
        let name = app.core.groups[gi].name.clone();
        app.proxy_ui.expanded.insert(name.clone());
        app.proxy_ui.locate_group = Some(name);
        app.proxy_ui.locate_wait = 1;
        ui.request_repaint();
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

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str, delay: Delay) -> ProxyNode {
        ProxyNode {
            name: name.into(),
            proto: "Vless".into(),
            tags: Vec::new(),
            delay,
        }
    }

    fn group(name: &str, kind: GroupKind, nodes: Vec<ProxyNode>) -> ProxyGroup {
        ProxyGroup {
            name: name.into(),
            kind,
            nodes,
            selected: 0,
            fixed: String::new(),
            icon: String::new(),
        }
    }

    #[test]
    fn load_balance_delay_averages_measured_members() {
        let groups = vec![group(
            "香港节点",
            GroupKind::LoadBalance,
            vec![
                node("a", Delay::Ms(100)),
                node("b", Delay::Ms(201)),
                node("c", Delay::Timeout),
                node("d", Delay::Untested),
            ],
        )];
        let testing = HashSet::new();
        assert_eq!(
            group_delay(&groups, "香港节点", &testing, 0),
            Some((Delay::Ms(151), false))
        );

        let all_timeout = vec![group(
            "日本节点",
            GroupKind::LoadBalance,
            vec![node("e", Delay::Timeout), node("f", Delay::Timeout)],
        )];
        assert_eq!(
            group_delay(&all_timeout, "日本节点", &testing, 0),
            Some((Delay::Timeout, false))
        );
    }

    #[test]
    fn group_tile_resolves_selector_to_load_balance_average() {
        let groups = vec![
            group(
                "节点选择",
                GroupKind::Selector,
                vec![
                    ProxyNode {
                        name: "香港节点".into(),
                        proto: "分组".into(),
                        tags: Vec::new(),
                        delay: Delay::Untested,
                    },
                    node("DIRECT", Delay::Ms(20)),
                ],
            ),
            group(
                "香港节点",
                GroupKind::LoadBalance,
                vec![node("a", Delay::Ms(80)), node("b", Delay::Ms(120))],
            ),
        ];
        let testing = HashSet::from(["b".to_string()]);
        assert_eq!(
            resolved_delay(&groups, &groups[0].nodes[0], &testing, 0),
            (Delay::Ms(100), true)
        );
    }
}
