use cpui::{Align, IconName, TableColumn, Ui};

use crate::app::{NetFilter, Rstar};
use crate::model::{Net, fmt_bytes, fmt_duration};
use crate::widgets;

pub fn show(app: &mut Rstar, ui: &mut Ui<'_>) {
    let t = ui.theme();
    let query = app.conn_ui.query.trim().to_lowercase();
    let net_filter = app.conn_ui.net;
    let tcp = app
        .core
        .connections
        .iter()
        .filter(|c| c.net == Net::Tcp)
        .count();
    let total = app.core.connections.len();
    let udp = total - tcp;

    ui.column().fill().p(24.0).gap(14.0).children(|ui| {
        widgets::page_header(
            ui,
            "连接",
            "当前活动的网络连接 · 双击查看详情",
            |ui| {
                if ui
                    .button("关闭全部")
                    .icon(IconName::Ban)
                    .outline()
                    .disabled(total == 0)
                    .clicked()
                {
                    ui.open_dialog("close_all");
                }
            },
        );

        ui.row().w_fill().items_center().gap(10.0).children(|ui| {
            ui.text_input(&mut app.conn_ui.query)
                .placeholder("搜索主机、规则、链路或进程")
                .icon(IconName::Search)
                .clearable()
                .w(300.0);
            ui.segmented(&mut app.conn_ui.net)
                .small()
                .aria_label("网络类型")
                .children(|group| {
                    group.item(NetFilter::All, "全部");
                    group.item(NetFilter::Tcp, "TCP");
                    group.item(NetFilter::Udp, "UDP");
                });
            ui.text(format!("TCP {tcp} · UDP {udp}"))
                .text_sm()
                .muted()
                .tabular_nums(true);
            ui.spacer();
        });

        if total == 0 {
            let empty = cpui::Style::column()
                .fill()
                .justify_center()
                .items_center()
                .gap(10.0)
                .rounded(t.radius_lg + 2.0)
                .bg(widgets::soft_bg(&t));
            ui.container(empty).children(|ui| {
                ui.empty("暂无活动连接")
                    .icon(IconName::ArrowLeftRight)
                    .description("新的请求会在产生流量时显示在这里。");
            });
            return;
        }

        let shown: Vec<usize> = app
            .core
            .connections
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                net_filter.accepts(c.net)
                    && (query.is_empty()
                        || c.host.to_lowercase().contains(&query)
                        || c.rule.to_lowercase().contains(&query)
                        || c.chain.to_lowercase().contains(&query)
                        || c.process.to_lowercase().contains(&query))
            })
            .map(|(i, _)| i)
            .collect();

        if shown.is_empty() {
            ui.empty("没有匹配的连接")
                .icon(IconName::Search)
                .description("尝试调整搜索关键词，或切换网络类型筛选。");
            return;
        }

        let columns = [
            TableColumn::new("主机").w_fill(),
            TableColumn::new("网络").w(48.0),
            TableColumn::new("规则").w(206.0),
            TableColumn::new("链路").w(176.0),
            TableColumn::new("上传").w(66.0).align(Align::End),
            TableColumn::new("下载").w(72.0).align(Align::End),
            TableColumn::new("时长").w(66.0).align(Align::End),
            TableColumn::new("").w(34.0),
        ];

        let mut selected = app.conn_ui.selected.as_ref().and_then(|id| {
            shown
                .iter()
                .position(|&idx| app.core.connections[idx].id == *id)
        });
        let mut close_id: Option<String> = None;
        let mut open_detail: Option<String> = None;
        let response = ui
            .table(&columns, shown.len())
            .h_fill()
            .row_height(36.0)
            .selected(&mut selected)
            .show(|row, i| {
                let conn = &app.core.connections[shown[i]];
                row.text(&conn.host);
                row.text(conn.net.label()).text_sm().muted();
                row.text(&conn.rule).text_sm().mono().muted();
                row.text(&conn.chain).text_sm().muted();
                row.text(fmt_bytes(conn.up)).text_sm().tabular_nums(true);
                row.text(fmt_bytes(conn.down)).text_sm().tabular_nums(true);
                row.text(fmt_duration(conn.duration()))
                    .text_sm()
                    .muted()
                    .tabular_nums(true);
                row.cell(|ui| {
                    if ui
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
            && let Some(&idx) = shown.get(row)
        {
            open_detail = Some(app.core.connections[idx].id.clone());
        }
        app.conn_ui.selected = selected
            .and_then(|row| shown.get(row))
            .map(|&idx| app.core.connections[idx].id.clone());
        if let Some(id) = close_id {
            app.core.close_connection(&id);
            if app.conn_ui.selected.as_deref() == Some(id.as_str()) {
                app.conn_ui.selected = None;
            }
            app.notify_info("已关闭连接");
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
        let n = app.core.connections.len();
        app.core.close_all_connections();
        app.conn_ui.selected = None;
        app.notify_info(format!("已关闭 {n} 个连接"));
    }

    if let Some(id) = &app.conn_ui.detail {
        let found = app
            .core
            .connections
            .iter()
            .find(|c| &c.id == id)
            .cloned();
        let mut close = false;
        let _ = ui.dialog("conn_detail").title("连接详情").children(|ui| {
            match &found {
                Some(c) => {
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
                            list.item("时长").text(fmt_duration(c.duration()));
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
