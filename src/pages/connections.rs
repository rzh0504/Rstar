use cpui::{Align, IconName, TableColumn, Ui};

use crate::app::{ConnView, NetFilter, Rstar};
use crate::model::{ClosedConnection, Connection, Net, fmt_bytes, fmt_duration};
use crate::widgets;

#[derive(Clone, Copy)]
enum Item<'a> {
    Active(&'a Connection),
    Closed(&'a ClosedConnection),
}

impl<'a> Item<'a> {
    fn conn(self) -> &'a Connection {
        match self {
            Item::Active(conn) => conn,
            Item::Closed(closed) => &closed.conn,
        }
    }

    fn duration(self) -> u64 {
        match self {
            Item::Active(conn) => conn.duration(),
            Item::Closed(closed) => closed.duration(),
        }
    }
}

fn matches_query(conn: &Connection, query: &str) -> bool {
    conn.host.to_lowercase().contains(query)
        || conn.rule.to_lowercase().contains(query)
        || conn.chain.to_lowercase().contains(query)
        || conn.process.to_lowercase().contains(query)
}

pub fn show(app: &mut Rstar, ui: &mut Ui<'_>) {
    let t = ui.theme();
    let active_len = app.core.connections.len();

    ui.column().fill().p(24.0).gap(14.0).children(|ui| {
        widgets::page_header(
            ui,
            "连接",
            "活动与最近关闭的网络连接 · 双击查看详情",
            |ui| {
                if ui
                    .button("关闭全部")
                    .icon(IconName::Ban)
                    .outline()
                    .disabled(active_len == 0)
                    .clicked()
                {
                    ui.open_dialog("close_all");
                }
            },
        );

        let mut view = app.conn_ui.view;
        ui.row().w_fill().items_center().gap(10.0).children(|ui| {
            ui.text_input(&mut app.conn_ui.query)
                .placeholder("搜索主机、规则、链路或进程")
                .icon(IconName::Search)
                .clearable()
                .w(240.0);
            let view_changed = ui
                .segmented(&mut view)
                .small()
                .aria_label("连接视图")
                .children(|group| {
                    group.item(ConnView::Active, "活动");
                    group.item(ConnView::Closed, "已关闭");
                });
            if view_changed {
                app.conn_ui.view = view;
                app.conn_ui.selected = None;
            }
            ui.segmented(&mut app.conn_ui.net)
                .small()
                .aria_label("网络类型")
                .children(|group| {
                    group.item(NetFilter::All, "全部");
                    group.item(NetFilter::Tcp, "TCP");
                    group.item(NetFilter::Udp, "UDP");
                });
            let (tcp, total) = match view {
                ConnView::Active => (
                    app.core
                        .connections
                        .iter()
                        .filter(|c| c.net == Net::Tcp)
                        .count(),
                    app.core.connections.len(),
                ),
                ConnView::Closed => (
                    app.core
                        .closed_connections
                        .iter()
                        .filter(|c| c.conn.net == Net::Tcp)
                        .count(),
                    app.core.closed_connections.len(),
                ),
            };
            ui.spacer();
            ui.text(format!("TCP {tcp} · UDP {}", total - tcp))
                .text_sm()
                .muted()
                .tabular_nums(true);
        });

        let total = match view {
            ConnView::Active => app.core.connections.len(),
            ConnView::Closed => app.core.closed_connections.len(),
        };
        if total == 0 {
            let (title, description) = match view {
                ConnView::Active => ("暂无活动连接", "新的请求会在产生流量时显示在这里。"),
                ConnView::Closed => (
                    "暂无已关闭连接",
                    "连接关闭后最多保留最近 500 条记录。",
                ),
            };
            let empty = cpui::Style::column()
                .fill()
                .justify_center()
                .items_center()
                .gap(10.0)
                .rounded(t.radius_lg + 2.0)
                .bg(widgets::soft_bg(&t));
            ui.container(empty).children(|ui| {
                ui.empty(title)
                    .icon(IconName::ArrowLeftRight)
                    .description(description);
            });
            return;
        }

        let query = app.conn_ui.query.trim().to_lowercase();
        let net_filter = app.conn_ui.net;
        let mut items: Vec<Item> = match view {
            ConnView::Active => app
                .core
                .connections
                .iter()
                .filter(|c| {
                    net_filter.accepts(c.net) && (query.is_empty() || matches_query(c, &query))
                })
                .map(Item::Active)
                .collect(),
            ConnView::Closed => app
                .core
                .closed_connections
                .iter()
                .filter(|c| {
                    net_filter.accepts(c.conn.net)
                        && (query.is_empty() || matches_query(&c.conn, &query))
                })
                .map(Item::Closed)
                .collect(),
        };
        if let Some(sort) = app.conn_ui.sort {
            items.sort_by(|&a, &b| {
                let (ca, cb) = (a.conn(), b.conn());
                let ord = match sort.column {
                    0 => ca.host.to_lowercase().cmp(&cb.host.to_lowercase()),
                    2 => ca.rule.cmp(&cb.rule),
                    3 => ca.chain.cmp(&cb.chain),
                    4 => ca.up.cmp(&cb.up),
                    5 => ca.down.cmp(&cb.down),
                    _ => a.duration().cmp(&b.duration()),
                };
                sort.order(ord)
            });
        }

        if items.is_empty() {
            ui.empty("没有匹配的连接")
                .icon(IconName::Search)
                .description("尝试调整搜索关键词，或切换网络类型筛选。");
            return;
        }

        let columns = [
            TableColumn::new("主机").w_fill().sortable(),
            TableColumn::new("网络").w(48.0),
            TableColumn::new("规则").w(206.0).sortable(),
            TableColumn::new("链路").w(176.0).sortable(),
            TableColumn::new("上传").w(66.0).align(Align::End).sortable(),
            TableColumn::new("下载").w(72.0).align(Align::End).sortable(),
            TableColumn::new("时长").w(66.0).align(Align::End).sortable(),
            TableColumn::new("").w(34.0),
        ];

        let mut selected = app.conn_ui.selected.as_ref().and_then(|id| {
            items.iter().position(|item| item.conn().id == *id)
        });
        let mut close_id: Option<String> = None;
        let mut open_detail: Option<String> = None;
        let response = ui
            .table(&columns, items.len())
            .h_fill()
            .row_height(36.0)
            .selected(&mut selected)
            .sort(&mut app.conn_ui.sort)
            .show(|row, i| {
                let item = items[i];
                let conn = item.conn();
                row.text(&conn.host);
                row.text(conn.net.label()).text_sm().muted();
                row.text(&conn.rule).text_sm().mono().muted();
                row.text(&conn.chain).text_sm().muted();
                row.text(fmt_bytes(conn.up)).text_sm().tabular_nums(true);
                row.text(fmt_bytes(conn.down)).text_sm().tabular_nums(true);
                row.text(fmt_duration(item.duration()))
                    .text_sm()
                    .muted()
                    .tabular_nums(true);
                row.cell(|ui| {
                    if matches!(item, Item::Active(_))
                        && ui
                            .button("")
                            .icon(IconName::Close)
                            .icon_only()
                            .ghost()
                            .small()
                            .tooltip("关闭连接")
                            .clicked()
                    {
                        close_id = Some(conn.id.clone());
                    }
                });
            });
        if let Some(row) = response.activated()
            && let Some(item) = items.get(row)
        {
            open_detail = Some(item.conn().id.clone());
        }
        app.conn_ui.selected = if response.sort_changed() {
            None
        } else {
            selected
                .and_then(|row| items.get(row))
                .map(|item| item.conn().id.clone())
        };
        if let Some(id) = close_id {
            app.core.close_connection(&id);
            if app.conn_ui.selected.as_deref() == Some(id.as_str()) {
                app.conn_ui.selected = None;
            }
        }
        if let Some(id) = open_detail {
            app.conn_ui.detail = Some(id);
            ui.open_dialog("conn_detail");
        }
    });
}

pub fn dialogs(app: &mut Rstar, ui: &mut Ui<'_>) {
    let confirmed = ui
        .alert_dialog("close_all", "关闭全部连接？")
        .description("所有活动连接将被中断，应用会在需要时重新建立连接。")
        .cancel("取消")
        .confirm("全部关闭")
        .danger()
        .confirmed();
    if confirmed {
        app.core.close_all_connections();
        app.conn_ui.selected = None;
    }

    if let Some(id) = &app.conn_ui.detail {
        let found: Option<(Connection, u64, bool)> =
            if let Some(c) = app.core.connections.iter().find(|c| &c.id == id) {
                Some((c.clone(), c.duration(), false))
            } else {
                app.core
                    .closed_connections
                    .iter()
                    .find(|c| &c.conn.id == id)
                    .map(|c| (c.conn.clone(), c.duration(), true))
            };
        let mut close = false;
        let _ = ui.dialog("conn_detail").title("连接详情").children(|ui| {
            match &found {
                Some((c, duration, closed)) => {
                    ui.column().w_fill().gap(12.0).children(|ui| {
                        ui.description_list().children(|list| {
                            list.item("主机").text(&c.host);
                            list.item("目标地址").text(&c.dest);
                            list.item("进程").text(&c.process);
                            list.item("网络").text(c.net.label());
                            list.item("规则").text(&c.rule);
                            list.item("链路").text(&c.chain);
                            list.item("上传").text(fmt_bytes(c.up));
                            list.item("下载").text(fmt_bytes(c.down));
                            list.item("时长").text(fmt_duration(*duration));
                            if *closed {
                                list.item("状态").text("已关闭");
                            }
                        });
                        ui.row().w_fill().justify_end().children(|ui| {
                            if ui.button("关闭").outline().clicked() {
                                close = true;
                            }
                        });
                    });
                }
                None => {
                    ui.text("该连接已关闭。").muted();
                    if ui.button("关闭").outline().clicked() {
                        close = true;
                    }
                }
            }
        });
        if close {
            app.conn_ui.detail = None;
            ui.close_dialog("conn_detail");
        } else if ui.dialog_dismissed("conn_detail") {
            app.conn_ui.detail = None;
        }
    }
}
