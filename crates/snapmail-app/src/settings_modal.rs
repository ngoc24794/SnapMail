use cpui::{Color, IconName, Key, Scrollbar, Style, Ui};
use snapmail_core::{
    new_id, AccountSettings, AppCommand, ConnectionTestResult, Folder, Label, MailRule,
    RuleActions, RuleConditions, RuleMatchMode, TlsMode, FOLDER_ARCHIVE, FOLDER_INBOX,
    FOLDER_TRASH,
};

use crate::theme::{
    Theme, BODY_SM, HEADLINE_LG, LABEL_MD, LABEL_SM, LG, MD, MONO_SM, RADIUS_DEFAULT, RADIUS_FULL,
    RADIUS_MD, RADIUS_SM, SM, TITLE_MD, TITLE_SM, XL, XS,
};
use crate::worker::WorkerHandle;

const LABEL_PALETTE: [&str; 6] = [
    "#7C3AED", "#059669", "#D97706", "#2563EB", "#DC2626", "#0891B2",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Accounts,
    MailRules,
    FoldersLabels,
    General,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum StatusBanner {
    Info(String),
    Error(String),
}

pub struct SettingsModalState {
    pub is_open: bool,
    pub active_tab: SettingsTab,

    // Account settings form state
    account_id: String,
    display_name: String,
    email: String,
    username: String,
    password: String,
    show_password: bool,
    pop3_host: String,
    pop3_port_str: String,
    pop3_tls: TlsMode,
    smtp_host: String,
    smtp_port_str: String,
    smtp_tls: TlsMode,
    allow_insecure_tls: bool,
    is_testing_connection: bool,
    connection_result: Option<ConnectionTestResult>,
    account_banner: Option<StatusBanner>,

    // Mail Rules editor state
    editing_rule_id: Option<String>,
    editing_rule_priority: i32,
    rule_name: String,
    rule_enabled: bool,
    rule_match_mode: RuleMatchMode,
    rule_sender_list_text: String,
    rule_subject_contains: String,
    rule_has_attachments: bool,
    rule_move_enabled: bool,
    rule_target_folder: String,
    rule_label_ids: Vec<String>,
    rule_mark_read: bool,
    rule_star: bool,
    rule_stop_processing: bool,
    rules_banner: Option<StatusBanner>,

    // Folders & Labels manager state
    new_folder_name: String,
    renaming_folder_id: Option<String>,
    renaming_folder_name: String,
    new_label_name: String,
    new_label_color: String,
    folders_banner: Option<StatusBanner>,
}

impl Default for SettingsModalState {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsModalState {
    pub fn new() -> Self {
        Self {
            is_open: false,
            active_tab: SettingsTab::Accounts,

            account_id: String::new(),
            display_name: String::new(),
            email: String::new(),
            username: String::new(),
            password: String::new(),
            show_password: false,
            pop3_host: String::new(),
            pop3_port_str: "995".to_string(),
            pop3_tls: TlsMode::ImplicitTls,
            smtp_host: String::new(),
            smtp_port_str: "465".to_string(),
            smtp_tls: TlsMode::ImplicitTls,
            allow_insecure_tls: false,
            is_testing_connection: false,
            connection_result: None,
            account_banner: None,

            editing_rule_id: None,
            editing_rule_priority: 10,
            rule_name: "New Rule".to_string(),
            rule_enabled: true,
            rule_match_mode: RuleMatchMode::Any,
            rule_sender_list_text: String::new(),
            rule_subject_contains: String::new(),
            rule_has_attachments: false,
            rule_move_enabled: false,
            rule_target_folder: FOLDER_ARCHIVE.to_string(),
            rule_label_ids: Vec::new(),
            rule_mark_read: false,
            rule_star: false,
            rule_stop_processing: true,
            rules_banner: None,

            new_folder_name: String::new(),
            renaming_folder_id: None,
            renaming_folder_name: String::new(),
            new_label_name: String::new(),
            new_label_color: LABEL_PALETTE[0].to_string(),
            folders_banner: None,
        }
    }

    pub fn open(&mut self, tab: SettingsTab) {
        self.is_open = true;
        self.active_tab = tab;
        self.account_banner = None;
        self.rules_banner = None;
        self.folders_banner = None;
    }

    pub fn close(&mut self) {
        self.is_open = false;
    }

    pub fn open_new_rule_for_sender(&mut self, sender_email: &str) {
        let trimmed = sender_email.trim();
        self.is_open = true;
        self.active_tab = SettingsTab::MailRules;
        self.editing_rule_id = None;
        self.editing_rule_priority = 10;
        self.rule_name = if trimmed.is_empty() {
            "New Rule".to_string()
        } else {
            format!("Rule for {trimmed}")
        };
        self.rule_enabled = true;
        self.rule_match_mode = RuleMatchMode::Any;
        self.rule_sender_list_text = trimmed.to_string();
        self.rule_subject_contains.clear();
        self.rule_has_attachments = false;
        self.rule_move_enabled = false;
        self.rule_target_folder = FOLDER_ARCHIVE.to_string();
        self.rule_label_ids.clear();
        self.rule_mark_read = false;
        self.rule_star = false;
        self.rule_stop_processing = true;
        self.rules_banner = None;
    }

    pub fn on_account_settings_loaded(&mut self, settings: AccountSettings) {
        self.account_id = settings.id;
        self.display_name = settings.display_name;
        self.email = settings.email;
        self.username = settings.username;
        self.password.clear();
        self.pop3_host = settings.pop3_host;
        self.pop3_port_str = if settings.pop3_port == 0 {
            "995".to_string()
        } else {
            settings.pop3_port.to_string()
        };
        self.pop3_tls = settings.pop3_tls;
        self.smtp_host = settings.smtp_host;
        self.smtp_port_str = if settings.smtp_port == 0 {
            "465".to_string()
        } else {
            settings.smtp_port.to_string()
        };
        self.smtp_tls = settings.smtp_tls;
        self.allow_insecure_tls = settings.allow_insecure_tls;
    }

    pub fn on_account_settings_saved(&mut self, settings: AccountSettings) {
        self.on_account_settings_loaded(settings);
        self.account_banner = Some(StatusBanner::Info(
            "Account settings saved securely.".to_string(),
        ));
    }

    pub fn on_connection_test_finished(&mut self, result: ConnectionTestResult) {
        self.is_testing_connection = false;
        self.account_banner = None;
        self.connection_result = Some(result);
    }

    pub fn on_rules_loaded(&mut self, rules: &[MailRule]) {
        if let Some(editing_id) = self.editing_rule_id.clone() {
            if let Some(updated) = rules.iter().find(|r| r.id == editing_id) {
                self.load_rule_into_editor(updated);
            } else {
                self.reset_rule_editor(rules);
            }
        } else if self.rule_sender_list_text.is_empty() && !rules.is_empty() {
            let mut sorted: Vec<&MailRule> = rules.iter().collect();
            sorted.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.name.cmp(&b.name)));
            if let Some(first) = sorted.first() {
                self.load_rule_into_editor(first);
            }
        }
    }

    pub fn on_rules_run_finished(&mut self, folder: &str, modified_count: usize) {
        self.rules_banner = Some(StatusBanner::Info(format!(
            "Applied rules on '{folder}': {modified_count} messages updated"
        )));
    }

    pub fn on_error(&mut self, msg: &str) {
        self.is_testing_connection = false;
        let banner = StatusBanner::Error(msg.to_string());
        match self.active_tab {
            SettingsTab::Accounts => self.account_banner = Some(banner),
            SettingsTab::MailRules => self.rules_banner = Some(banner),
            SettingsTab::FoldersLabels => self.folders_banner = Some(banner),
            SettingsTab::General => {}
        }
    }

    fn load_rule_into_editor(&mut self, rule: &MailRule) {
        self.editing_rule_id = Some(rule.id.clone());
        self.editing_rule_priority = rule.priority;
        self.rule_name = rule.name.clone();
        self.rule_enabled = rule.enabled;
        self.rule_match_mode = rule.match_mode;
        self.rule_sender_list_text = rule.conditions.sender_list.join("\n");
        self.rule_subject_contains = rule.conditions.subject_contains.clone().unwrap_or_default();
        self.rule_has_attachments = rule.conditions.has_attachments.unwrap_or(false);
        self.rule_move_enabled = rule.actions.move_to_folder.is_some();
        self.rule_target_folder = rule
            .actions
            .move_to_folder
            .clone()
            .unwrap_or_else(|| FOLDER_ARCHIVE.to_string());
        self.rule_label_ids = rule.actions.apply_label_ids.clone();
        self.rule_mark_read = rule.actions.mark_read;
        self.rule_star = rule.actions.star;
        self.rule_stop_processing = rule.stop_processing;
    }

    fn reset_rule_editor(&mut self, existing_rules: &[MailRule]) {
        self.editing_rule_id = None;
        self.editing_rule_priority = existing_rules
            .iter()
            .map(|r| r.priority)
            .max()
            .unwrap_or(0)
            + 10;
        self.rule_name = "New Rule".to_string();
        self.rule_enabled = true;
        self.rule_match_mode = RuleMatchMode::Any;
        self.rule_sender_list_text.clear();
        self.rule_subject_contains.clear();
        self.rule_has_attachments = false;
        self.rule_move_enabled = false;
        self.rule_target_folder = FOLDER_ARCHIVE.to_string();
        self.rule_label_ids.clear();
        self.rule_mark_read = false;
        self.rule_star = false;
        self.rule_stop_processing = true;
    }

    fn validate_account_form(&self, is_vi: bool) -> Result<AccountSettings, String> {
        let email = self.email.trim();
        if email.is_empty() || !email.contains('@') {
            return Err(if is_vi {
                "Vui lòng nhập địa chỉ email hợp lệ.".to_string()
            } else {
                "Please enter a valid email address.".to_string()
            });
        }
        let pop3_host = self.pop3_host.trim();
        if pop3_host.is_empty() {
            return Err(if is_vi {
                "Vui lòng nhập máy chủ POP3.".to_string()
            } else {
                "POP3 host is required.".to_string()
            });
        }
        let pop3_port = self
            .pop3_port_str
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0)
            .ok_or_else(|| {
                if is_vi {
                    "Cổng POP3 phải từ 1 đến 65535.".to_string()
                } else {
                    "POP3 port must be between 1 and 65535.".to_string()
                }
            })?;

        let smtp_host = self.smtp_host.trim();
        if smtp_host.is_empty() {
            return Err(if is_vi {
                "Vui lòng nhập máy chủ SMTP.".to_string()
            } else {
                "SMTP host is required.".to_string()
            });
        }
        let smtp_port = self
            .smtp_port_str
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0)
            .ok_or_else(|| {
                if is_vi {
                    "Cổng SMTP phải từ 1 đến 65535.".to_string()
                } else {
                    "SMTP port must be between 1 and 65535.".to_string()
                }
            })?;

        let username = if self.username.trim().is_empty() {
            email.to_string()
        } else {
            self.username.trim().to_string()
        };

        Ok(AccountSettings {
            id: self.account_id.clone(),
            email: email.to_string(),
            display_name: self.display_name.trim().to_string(),
            username,
            pop3_host: pop3_host.to_string(),
            pop3_port,
            pop3_tls: self.pop3_tls,
            smtp_host: smtp_host.to_string(),
            smtp_port,
            smtp_tls: self.smtp_tls,
            allow_insecure_tls: self.allow_insecure_tls,
        })
    }

    fn build_rule_from_editor(&self, existing_rules: &[MailRule]) -> Result<MailRule, String> {
        let name = self.rule_name.trim();
        if name.is_empty() {
            return Err("Rule name is required.".to_string());
        }
        let sender_list = parse_sender_list(&self.rule_sender_list_text);
        let subject_contains = {
            let s = self.rule_subject_contains.trim();
            if s.is_empty() {
                None
            } else {
                Some(s.to_string())
            }
        };
        let has_attachments = if self.rule_has_attachments {
            Some(true)
        } else {
            None
        };

        if sender_list.is_empty() && subject_contains.is_none() && has_attachments.is_none() {
            return Err("Add at least one condition (sender, subject, or attachments).".to_string());
        }

        let id = self.editing_rule_id.clone().unwrap_or_else(new_id);
        let priority = if self.editing_rule_id.is_some() {
            self.editing_rule_priority
        } else {
            existing_rules.iter().map(|r| r.priority).max().unwrap_or(0) + 10
        };

        let move_to_folder = if self.rule_move_enabled && !self.rule_target_folder.trim().is_empty()
        {
            Some(self.rule_target_folder.clone())
        } else {
            None
        };

        Ok(MailRule {
            id,
            name: name.to_string(),
            enabled: self.rule_enabled,
            priority,
            match_mode: self.rule_match_mode,
            conditions: RuleConditions {
                sender_list,
                subject_contains,
                has_attachments,
            },
            actions: RuleActions {
                move_to_folder,
                apply_label_ids: self.rule_label_ids.clone(),
                mark_read: self.rule_mark_read,
                star: self.rule_star,
            },
            stop_processing: self.rule_stop_processing,
        })
    }
}

pub struct SettingsRenderCtx<'a> {
    pub theme: &'a Theme,
    pub is_vi: bool,
    pub folders: &'a [Folder],
    pub labels: &'a [Label],
    pub rules: &'a [MailRule],
    pub worker: &'a WorkerHandle,
}

pub fn parse_sender_list(raw: &str) -> Vec<String> {
    raw.split([',', '\n', '\r'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn render_settings_modal(
    ui: &mut Ui,
    state: &mut SettingsModalState,
    ctx: &SettingsRenderCtx<'_>,
) {
    if !state.is_open {
        return;
    }

    if ui.key_pressed(Key::Escape) {
        state.close();
        return;
    }

    let t = ctx.theme;
    let scrim_color = t.on_surface.alpha(0.30);

    ui.container(
        Style::column()
            .absolute()
            .inset(0.0)
            .bg(scrim_color)
            .center()
            .p(XL),
    )
    .children(|ui| {
        ui.container(
            Style::row()
                .w(920.0)
                .h(640.0)
                .bg(t.surface)
                .border(1.0, t.outline_strong)
                .rounded(RADIUS_MD)
                .p(1.0)
                .overflow_hidden(),
        )
        .children(|ui| {
            render_left_nav(ui, state, ctx);
            ui.container(Style::column().w(1.0).h_fill().bg(t.outline));
            ui.container(
                Style::column()
                    .w_fill()
                    .h_fill()
                    .bg(t.surface)
                    .rounded_r(RADIUS_MD - 1.0)
                    .overflow_hidden(),
            )
                .children(|ui| match state.active_tab {
                    SettingsTab::Accounts => {
                        ui.key("settings_tab_accounts", |ui| render_accounts_tab(ui, state, ctx));
                    }
                    SettingsTab::MailRules => {
                        ui.key("settings_tab_rules", |ui| render_rules_tab(ui, state, ctx));
                    }
                    SettingsTab::FoldersLabels => {
                        ui.key("settings_tab_folders_labels", |ui| {
                            render_folders_labels_tab(ui, state, ctx)
                        });
                    }
                    SettingsTab::General => {
                        ui.key("settings_tab_general", |ui| render_general_tab(ui, state, ctx));
                    }
                });
        });
    });
}

fn render_left_nav(ui: &mut Ui, state: &mut SettingsModalState, ctx: &SettingsRenderCtx<'_>) {
    let t = ctx.theme;
    let is_vi = ctx.is_vi;

    ui.container(
        Style::column()
            .w(200.0)
            .h_fill()
            .bg(t.surface_sidebar)
            .rounded_l(RADIUS_MD - 1.0)
            .p(LG)
            .justify_between(),
    )
    .children(|ui| {
        ui.column().w_fill().gap(LG).children(|ui| {
            ui.text(if is_vi { "Cài đặt" } else { "Settings" })
                .text_size(TITLE_MD)
                .font_semibold()
                .text_color(t.on_surface);

            let nav_items = [
                (
                    SettingsTab::Accounts,
                    IconName::Mail,
                    if is_vi { "Tài khoản" } else { "Accounts" },
                ),
                (
                    SettingsTab::MailRules,
                    IconName::Filter,
                    if is_vi { "Quy tắc thư" } else { "Mail Rules" },
                ),
                (
                    SettingsTab::FoldersLabels,
                    IconName::Folder,
                    if is_vi {
                        "Thư mục & Nhãn"
                    } else {
                        "Folders & Labels"
                    },
                ),
                (
                    SettingsTab::General,
                    IconName::Settings,
                    if is_vi { "Chung" } else { "General" },
                ),
            ];

            ui.column().w_fill().gap(XS).children(|ui| {
                for (tab, icon, label) in nav_items {
                    let active = state.active_tab == tab;
                    let bg = if active {
                        t.primary_tint
                    } else {
                        t.surface_sidebar
                    };
                    let fg = if active {
                        t.on_primary_tint
                    } else {
                        t.on_surface_muted
                    };
                    let icon_fg = if active { t.primary } else { t.on_surface_muted };

                    let ((), resp) = ui
                        .container(
                            Style::row()
                                .w_fill()
                                .bg(bg)
                                .rounded(RADIUS_DEFAULT)
                                .px(SM)
                                .py(SM)
                                .gap(SM)
                                .items_center(),
                        )
                        .hover(|s| {
                            if active {
                                s.bg(t.primary_tint)
                            } else {
                                s.bg(t.surface_hover)
                            }
                        })
                        .children_with_response(|ui| {
                            ui.icon(icon).size(16.0).text_color(icon_fg);
                            ui.text(label)
                                .text_size(LABEL_MD)
                                .text_color(fg)
                                .when(active, |el| el.font_medium());
                        });

                    if resp.clicked() {
                        state.active_tab = tab;
                    }
                }
            });
        });

        ui.column().w_fill().gap(SM).children(|ui| {
            ui.separator();
            ui.text("SnapMail v0.9.4")
                .text_size(MONO_SM)
                .text_color(t.on_surface_muted);
        });
    });
}

fn render_close_button(ui: &mut Ui, state: &mut SettingsModalState, is_vi: bool) {
    let tip = if is_vi {
        "Đóng cài đặt"
    } else {
        "Close settings"
    };
    if ui
        .button("")
        .icon(IconName::Close)
        .icon_only()
        .tooltip(tip)
        .ghost()
        .small()
        .clicked()
    {
        state.close();
    }
}

fn render_status_banner(ui: &mut Ui, t: &Theme, banner: &StatusBanner) {
    let (bg, border, fg, icon) = match banner {
        StatusBanner::Info(_) => {
            let bg = if t.is_dark {
                Color::hex(0x064E3B)
            } else {
                Color::hex(0xECFDF5)
            };
            let fg = if t.is_dark {
                Color::hex(0xA7F3D0)
            } else {
                Color::hex(0x065F46)
            };
            (bg, Color::hex(0x059669), fg, IconName::Check)
        }
        StatusBanner::Error(_) => {
            let bg = if t.is_dark {
                Color::hex(0x450A0A)
            } else {
                Color::hex(0xFEF2F2)
            };
            let fg = if t.is_dark {
                Color::hex(0xFECACA)
            } else {
                t.error
            };
            (bg, t.error, fg, IconName::Alert)
        }
    };
    let text = match banner {
        StatusBanner::Info(s) | StatusBanner::Error(s) => s.as_str(),
    };

    ui.container(
        Style::row()
            .w_fill()
            .bg(bg)
            .border(1.0, border)
            .rounded(RADIUS_DEFAULT)
            .px(MD)
            .py(SM)
            .gap(SM)
            .items_center(),
    )
    .children(|ui| {
        ui.icon(icon).size(15.0).text_color(fg);
        ui.text(text).text_size(LABEL_SM).text_color(fg);
    });
}

fn render_accounts_tab(ui: &mut Ui, state: &mut SettingsModalState, ctx: &SettingsRenderCtx<'_>) {
    let t = ctx.theme;
    let is_vi = ctx.is_vi;

    // Top Header
    ui.container(
        Style::row()
            .w_fill()
            .px(XL)
            .py(LG)
            .items_center()
            .justify_between()
            .gap(MD),
    )
    .children(|ui| {
        ui.text(if is_vi {
            "Tài khoản Email"
        } else {
            "Email Account"
        })
        .text_size(HEADLINE_LG)
        .font_semibold()
        .text_color(t.on_surface);

        ui.row().items_center().gap(SM).children(|ui| {
            let test_label = if state.is_testing_connection {
                if is_vi {
                    "Đang kiểm tra..."
                } else {
                    "Testing..."
                }
            } else if is_vi {
                "Kiểm tra kết nối"
            } else {
                "Test Connection"
            };
            if ui
                .button(test_label)
                .icon(IconName::Refresh)
                .small()
                .disabled(state.is_testing_connection)
                .clicked()
            {
                match state.validate_account_form(is_vi) {
                    Ok(settings) => {
                        state.is_testing_connection = true;
                        state.account_banner = None;
                        let pass = if state.password.is_empty() {
                            None
                        } else {
                            Some(state.password.clone())
                        };
                        ctx.worker.send(AppCommand::TestAccountConnection {
                            settings,
                            pop3_password: pass.clone(),
                            smtp_password: pass,
                        });
                    }
                    Err(msg) => {
                        state.account_banner = Some(StatusBanner::Error(msg));
                    }
                }
            }

            let save_label = if is_vi {
                "Lưu thay đổi"
            } else {
                "Save Changes"
            };
            if ui.button(save_label).primary().small().clicked() {
                match state.validate_account_form(is_vi) {
                    Ok(settings) => {
                        state.account_banner = None;
                        let pass = if state.password.is_empty() {
                            None
                        } else {
                            Some(state.password.clone())
                        };
                        ctx.worker.send(AppCommand::SaveAccountSettings {
                            settings,
                            pop3_password: pass.clone(),
                            smtp_password: pass,
                        });
                    }
                    Err(msg) => {
                        state.account_banner = Some(StatusBanner::Error(msg));
                    }
                }
            }

            render_close_button(ui, state, is_vi);
        });
    });

    ui.separator();

    // Scrollable Form Content
    ui.scroll()
        .w_fill()
        .h_fill()
        .scrollbar(Scrollbar::Hover)
        .children(|ui| {
            ui.column().w_fill().p(XL).gap(LG).children(|ui| {
                // Status / Connection Test Banner
                if let Some(banner) = &state.account_banner {
                    render_status_banner(ui, t, banner);
                } else if let Some(res) = &state.connection_result {
                    render_connection_test_banner(ui, t, res);
                }

                // Section 1: Identity & Credentials
                ui.column().w_fill().gap(MD).children(|ui| {
                    ui.text(if is_vi {
                        "Danh tính & Đăng nhập"
                    } else {
                        "Identity & Credentials"
                    })
                    .text_size(TITLE_SM)
                    .font_semibold()
                    .text_color(t.on_surface);

                    ui.row().w_fill().gap(MD).children(|ui| {
                        ui.column().w_fill().gap(XS).children(|ui| {
                            ui.text(if is_vi { "Tên hiển thị" } else { "Display Name" })
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);
                            ui.key("acc_display_name", |ui| {
                                ui.text_input(&mut state.display_name)
                                    .small()
                                    .w_fill()
                                    .placeholder("Ngoc Nguyen");
                            });
                        });

                        ui.column().w_fill().gap(XS).children(|ui| {
                            ui.text(if is_vi {
                                "Địa chỉ Email"
                            } else {
                                "Email Address"
                            })
                            .text_size(LABEL_SM)
                            .text_color(t.on_surface_muted);
                            ui.key("acc_email", |ui| {
                                ui.text_input(&mut state.email)
                                    .small()
                                    .mono()
                                    .w_fill()
                                    .placeholder("name@company.com");
                            });
                        });
                    });

                    ui.row().w_fill().gap(MD).children(|ui| {
                        ui.column().w_fill().gap(XS).children(|ui| {
                            ui.text(if is_vi {
                                "Tên đăng nhập"
                            } else {
                                "Username"
                            })
                            .text_size(LABEL_SM)
                            .text_color(t.on_surface_muted);
                            ui.key("acc_username", |ui| {
                                ui.text_input(&mut state.username)
                                    .small()
                                    .mono()
                                    .w_fill()
                                    .placeholder("name@company.com");
                            });
                        });

                        ui.column().w_fill().gap(XS).children(|ui| {
                            ui.row()
                                .w_fill()
                                .items_center()
                                .justify_between()
                                .children(|ui| {
                                    ui.text(if is_vi { "Mật khẩu" } else { "Password" })
                                        .text_size(LABEL_SM)
                                        .text_color(t.on_surface_muted);
                                    ui.text(if is_vi {
                                        "Lưu trong Windows Keyring"
                                    } else {
                                        "Stored in Windows Keyring"
                                    })
                                    .text_size(LABEL_SM)
                                    .text_color(t.on_surface_muted);
                                });

                            ui.row().w_fill().items_center().gap(XS).children(|ui| {
                                ui.key("acc_password", |ui| {
                                    let input = ui
                                        .text_input(&mut state.password)
                                        .small()
                                        .mono()
                                        .w_fill()
                                        .placeholder(if is_vi {
                                            "Để trống để giữ nguyên"
                                        } else {
                                            "Leave blank to keep existing"
                                        });
                                    if !state.show_password {
                                        input.password();
                                    }
                                });

                                let eye_icon = if state.show_password {
                                    IconName::EyeOff
                                } else {
                                    IconName::Eye
                                };
                                let eye_tip = if state.show_password {
                                    if is_vi { "Ẩn mật khẩu" } else { "Hide password" }
                                } else if is_vi {
                                    "Hiện mật khẩu"
                                } else {
                                    "Show password"
                                };
                                if ui
                                    .button("")
                                    .icon(eye_icon)
                                    .icon_only()
                                    .tooltip(eye_tip)
                                    .ghost()
                                    .small()
                                    .clicked()
                                {
                                    state.show_password = !state.show_password;
                                }
                            });
                        });
                    });
                });

                // Section 2: Incoming Mail (POP3)
                ui.container(
                    Style::column()
                        .w_fill()
                        .bg(t.surface)
                        .border(1.0, t.outline)
                        .rounded(RADIUS_DEFAULT)
                        .p(LG)
                        .gap(MD),
                )
                .children(|ui| {
                    ui.row()
                        .w_fill()
                        .items_center()
                        .justify_between()
                        .gap(SM)
                        .children(|ui| {
                            ui.text(if is_vi {
                                "Thư đến (POP3)"
                            } else {
                                "Incoming Mail (POP3)"
                            })
                            .text_size(TITLE_SM)
                            .font_semibold()
                            .text_color(t.on_surface);

                            ui.text(if is_vi {
                                "SnapMail không bao giờ xóa thư trên máy chủ POP3"
                            } else {
                                "SnapMail never deletes messages from your POP3 server"
                            })
                            .text_size(LABEL_SM)
                            .text_color(t.on_surface_muted);
                        });

                    ui.row().w_fill().gap(MD).children(|ui| {
                        ui.column().w_fill().gap(XS).children(|ui| {
                            ui.text(if is_vi { "Máy chủ" } else { "Host" })
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);
                            ui.key("pop3_host", |ui| {
                                ui.text_input(&mut state.pop3_host)
                                    .small()
                                    .mono()
                                    .w_fill()
                                    .placeholder("mail.company.com");
                            });
                        });

                        ui.column().w(84.0).gap(XS).children(|ui| {
                            ui.text(if is_vi { "Cổng" } else { "Port" })
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);
                            ui.key("pop3_port", |ui| {
                                ui.text_input(&mut state.pop3_port_str)
                                    .small()
                                    .mono()
                                    .w_fill()
                                    .placeholder("995");
                            });
                        });

                        ui.column().w(220.0).gap(XS).children(|ui| {
                            ui.text(if is_vi { "Bảo mật" } else { "Security" })
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);
                            let pop3_options = [
                                (TlsMode::StartTls, "STLS — Explicit TLS"),
                                (TlsMode::ImplicitTls, "POP3S — Implicit TLS"),
                                (TlsMode::LegacyTls, "Legacy TLS"),
                            ];
                            ui.key("pop3_tls", |ui| {
                                ui.select(&mut state.pop3_tls, &pop3_options).small().w_fill();
                            });
                        });
                    });
                });

                // Section 3: Outgoing Mail (SMTP)
                ui.container(
                    Style::column()
                        .w_fill()
                        .bg(t.surface)
                        .border(1.0, t.outline)
                        .rounded(RADIUS_DEFAULT)
                        .p(LG)
                        .gap(MD),
                )
                .children(|ui| {
                    ui.text(if is_vi {
                        "Thư đi (SMTP)"
                    } else {
                        "Outgoing Mail (SMTP)"
                    })
                    .text_size(TITLE_SM)
                    .font_semibold()
                    .text_color(t.on_surface);

                    ui.row().w_fill().gap(MD).children(|ui| {
                        ui.column().w_fill().gap(XS).children(|ui| {
                            ui.text(if is_vi { "Máy chủ" } else { "Host" })
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);
                            ui.key("smtp_host", |ui| {
                                ui.text_input(&mut state.smtp_host)
                                    .small()
                                    .mono()
                                    .w_fill()
                                    .placeholder("mail.company.com");
                            });
                        });

                        ui.column().w(84.0).gap(XS).children(|ui| {
                            ui.text(if is_vi { "Cổng" } else { "Port" })
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);
                            ui.key("smtp_port", |ui| {
                                ui.text_input(&mut state.smtp_port_str)
                                    .small()
                                    .mono()
                                    .w_fill()
                                    .placeholder("465");
                            });
                        });

                        ui.column().w(220.0).gap(XS).children(|ui| {
                            ui.text(if is_vi { "Bảo mật" } else { "Security" })
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);
                            let smtp_options = [
                                (TlsMode::StartTls, "STARTTLS"),
                                (TlsMode::ImplicitTls, "SMTPS"),
                                (TlsMode::LegacyTls, "Legacy TLS"),
                            ];
                            ui.key("smtp_tls", |ui| {
                                ui.select(&mut state.smtp_tls, &smtp_options).small().w_fill();
                            });
                        });
                    });
                });

                // Bottom Checkbox: Allow self-signed TLS
                ui.column().w_fill().gap(XS).children(|ui| {
                    ui.checkbox(
                        &mut state.allow_insecure_tls,
                        if is_vi {
                            "Cho phép chứng chỉ TLS tự ký / nội bộ (Không an toàn)"
                        } else {
                            "Allow self-signed / corporate TLS certificates (Insecure opt-in)"
                        },
                    );
                    let warn_fg = if t.is_dark {
                        Color::hex(0xFBBF24)
                    } else {
                        Color::hex(0x92400E)
                    };
                    ui.text(if is_vi {
                        "Chỉ bật tùy chọn này cho máy chủ nội bộ sử dụng chứng chỉ riêng."
                    } else {
                        "Only enable this for internal corporate mail relays using private root CAs."
                    })
                    .text_size(LABEL_SM)
                    .text_color(warn_fg);
                });
            });
        });
}

fn render_connection_test_banner(ui: &mut Ui, t: &Theme, res: &ConnectionTestResult) {
    let all_ok = res.pop3_ok && res.smtp_ok;
    let (bg, border) = if all_ok {
        let bg = if t.is_dark {
            Color::hex(0x064E3B)
        } else {
            Color::hex(0xECFDF5)
        };
        (bg, Color::hex(0x059669))
    } else {
        let bg = if t.is_dark {
            Color::hex(0x450A0A)
        } else {
            Color::hex(0xFEF2F2)
        };
        (bg, t.error)
    };

    ui.container(
        Style::column()
            .w_fill()
            .bg(bg)
            .border(1.0, border)
            .rounded(RADIUS_DEFAULT)
            .px(MD)
            .py(SM)
            .gap(XS),
    )
    .children(|ui| {
        render_protocol_status_line(ui, t, "POP3", res.pop3_ok, &res.pop3_message);
        render_protocol_status_line(ui, t, "SMTP", res.smtp_ok, &res.smtp_message);
    });
}

fn render_protocol_status_line(ui: &mut Ui, t: &Theme, proto: &str, ok: bool, msg: &str) {
    let fg = if ok {
        if t.is_dark {
            Color::hex(0xA7F3D0)
        } else {
            Color::hex(0x065F46)
        }
    } else if t.is_dark {
        Color::hex(0xFECACA)
    } else {
        t.error
    };
    let icon = if ok { IconName::Check } else { IconName::Alert };
    let status = if ok { "OK" } else { "Failed" };

    ui.row().w_fill().items_center().gap(SM).children(|ui| {
        ui.icon(icon).size(14.0).text_color(fg);
        ui.text(format!("{proto} {status}: {msg}"))
            .text_size(LABEL_SM)
            .text_color(fg)
            .truncate();
    });
}

fn render_rules_tab(ui: &mut Ui, state: &mut SettingsModalState, ctx: &SettingsRenderCtx<'_>) {
    let t = ctx.theme;
    let is_vi = ctx.is_vi;

    // Top Header
    ui.container(
        Style::row()
            .w_fill()
            .px(XL)
            .py(MD)
            .items_center()
            .justify_between()
            .gap(MD),
    )
    .children(|ui| {
        ui.column().gap(XS).children(|ui| {
            ui.text(if is_vi {
                "Quy tắc thư đến"
            } else {
                "Incoming Mail Rules"
            })
            .text_size(HEADLINE_LG)
            .font_semibold()
            .text_color(t.on_surface);

            ui.text(if is_vi {
                "Tự động phân loại thư đến vào thư mục và nhãn."
            } else {
                "Automatically organize incoming emails into folders and labels."
            })
            .text_size(BODY_SM)
            .text_color(t.on_surface_muted);
        });

        ui.row().items_center().gap(SM).children(|ui| {
            let run_label = if is_vi {
                "Chạy quy tắc ngay"
            } else {
                "Run Rules on Inbox Now"
            };
            if ui
                .button(run_label)
                .icon(IconName::Play)
                .small()
                .clicked()
            {
                ctx.worker
                    .send(AppCommand::RunRulesOnFolder(FOLDER_INBOX.to_string()));
            }

            let new_label = if is_vi {
                "Quy tắc mới"
            } else {
                "New Rule"
            };
            if ui
                .button(new_label)
                .icon(IconName::Plus)
                .primary()
                .small()
                .clicked()
            {
                state.reset_rule_editor(ctx.rules);
                state.rules_banner = None;
            }

            render_close_button(ui, state, is_vi);
        });
    });

    ui.separator();

    if let Some(banner) = &state.rules_banner {
        ui.container(Style::column().w_fill().px(LG).pt(SM))
            .children(|ui| {
                render_status_banner(ui, t, banner);
            });
    }

    // 2-Column Split: Left Rules List (260px) + Right Rule Editor
    ui.row().w_fill().h_fill().children(|ui| {
        render_rules_list_column(ui, state, ctx);
        ui.container(Style::column().w(1.0).h_fill().bg(t.outline));
        render_rule_editor_column(ui, state, ctx);
    });
}

fn render_rules_list_column(
    ui: &mut Ui,
    state: &mut SettingsModalState,
    ctx: &SettingsRenderCtx<'_>,
) {
    let t = ctx.theme;
    let is_vi = ctx.is_vi;

    let mut sorted_rules: Vec<MailRule> = ctx.rules.to_vec();
    sorted_rules.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.name.cmp(&b.name)));

    ui.container(Style::column().w(260.0).h_fill().bg(t.surface))
        .children(|ui| {
            ui.container(
                Style::row()
                    .w_fill()
                    .bg(t.surface_sidebar)
                    .px(MD)
                    .py(SM)
                    .items_center()
                    .justify_between(),
            )
            .children(|ui| {
                ui.text(if is_vi {
                    "THỨ TỰ ƯU TIÊN"
                } else {
                    "PRIORITY ORDER"
                })
                .text_size(LABEL_SM)
                .text_color(t.on_surface_muted);
                ui.text(format!("{} rules", sorted_rules.len()))
                    .text_size(MONO_SM)
                    .text_color(t.on_surface_muted);
            });

            ui.separator();

            ui.scroll()
                .w_fill()
                .h_fill()
                .scrollbar(Scrollbar::Hover)
                .children(|ui| {
                    if sorted_rules.is_empty() {
                        ui.column().w_fill().p(LG).gap(XS).children(|ui| {
                            ui.text(if is_vi {
                                "Chưa có quy tắc nào."
                            } else {
                                "No mail rules yet."
                            })
                            .text_size(BODY_SM)
                            .text_color(t.on_surface_muted);
                        });
                        return;
                    }

                    for idx in 0..sorted_rules.len() {
                        let rule = &sorted_rules[idx];
                        let selected = state.editing_rule_id.as_deref() == Some(rule.id.as_str());
                        let row_bg = if selected {
                            t.primary_tint
                        } else {
                            t.surface
                        };
                        let title_fg = if !rule.enabled {
                            t.on_surface_muted
                        } else {
                            t.on_surface
                        };
                        let summary_fg = if selected {
                            t.on_primary_tint
                        } else {
                            t.on_surface_muted
                        };

                        let mut move_up = false;
                        let mut move_down = false;
                        let mut toggle_enabled = false;

                        let ((), row_resp) = ui
                            .container(
                                Style::column()
                                    .w_fill()
                                    .bg(row_bg)
                                    .p(MD)
                                    .gap(XS),
                            )
                            .hover(|s| {
                                if selected {
                                    s.bg(t.primary_tint)
                                } else {
                                    s.bg(t.surface_hover)
                                }
                            })
                            .children_with_response(|ui| {
                                ui.row()
                                    .w_fill()
                                    .items_center()
                                    .justify_between()
                                    .gap(XS)
                                    .children(|ui| {
                                        ui.text(&rule.name)
                                            .text_size(TITLE_SM)
                                            .font_semibold()
                                            .text_color(title_fg)
                                            .truncate();

                                        ui.row().items_center().gap(2.0).children(|ui| {
                                            ui.key(("rule_up", &rule.id), |ui| {
                                                if ui
                                                    .button("")
                                                    .icon(IconName::ChevronUp)
                                                    .icon_only()
                                                    .tooltip(if is_vi {
                                                        "Đưa lên"
                                                    } else {
                                                        "Move rule up"
                                                    })
                                                    .ghost()
                                                    .small()
                                                    .disabled(idx == 0)
                                                    .clicked()
                                                {
                                                    move_up = true;
                                                }
                                            });
                                            ui.key(("rule_down", &rule.id), |ui| {
                                                if ui
                                                    .button("")
                                                    .icon(IconName::ChevronDown)
                                                    .icon_only()
                                                    .tooltip(if is_vi {
                                                        "Đưa xuống"
                                                    } else {
                                                        "Move rule down"
                                                    })
                                                    .ghost()
                                                    .small()
                                                    .disabled(idx + 1 >= sorted_rules.len())
                                                    .clicked()
                                                {
                                                    move_down = true;
                                                }
                                            });
                                            ui.key(("rule_toggle", &rule.id), |ui| {
                                                let mut enabled_val = rule.enabled;
                                                if ui.switch(&mut enabled_val, "").changed() {
                                                    toggle_enabled = true;
                                                }
                                            });
                                        });
                                    });

                                let summary =
                                    format_rule_summary(rule, ctx.folders, ctx.labels, is_vi);
                                ui.text(summary)
                                    .text_size(BODY_SM)
                                    .text_color(summary_fg)
                                    .truncate();
                            });

                        ui.separator();

                        if toggle_enabled {
                            let mut updated = rule.clone();
                            updated.enabled = !updated.enabled;
                            ctx.worker.send(AppCommand::SaveRule(updated));
                        } else if move_up && idx > 0 {
                            swap_rule_priorities(&sorted_rules, idx, idx - 1, ctx.worker);
                        } else if move_down && idx + 1 < sorted_rules.len() {
                            swap_rule_priorities(&sorted_rules, idx, idx + 1, ctx.worker);
                        } else if row_resp.clicked() {
                            state.load_rule_into_editor(rule);
                            state.rules_banner = None;
                        }
                    }
                });
        });
}

fn swap_rule_priorities(
    sorted_rules: &[MailRule],
    idx_a: usize,
    idx_b: usize,
    worker: &WorkerHandle,
) {
    let mut a = sorted_rules[idx_a].clone();
    let mut b = sorted_rules[idx_b].clone();
    let pa = (idx_a as i32 + 1) * 10;
    let pb = (idx_b as i32 + 1) * 10;
    a.priority = pb;
    b.priority = pa;
    worker.send(AppCommand::SaveRule(a));
    worker.send(AppCommand::SaveRule(b));
}

fn format_rule_summary(rule: &MailRule, folders: &[Folder], labels: &[Label], is_vi: bool) -> String {
    let mut cond_parts = Vec::new();
    if !rule.conditions.sender_list.is_empty() {
        cond_parts.push(if is_vi {
            format!("Từ danh sách ({})", rule.conditions.sender_list.len())
        } else {
            format!("From in list ({})", rule.conditions.sender_list.len())
        });
    }
    if let Some(subj) = &rule.conditions.subject_contains {
        if !subj.trim().is_empty() {
            cond_parts.push(format!("Subject '{subj}'"));
        }
    }
    if rule.conditions.has_attachments == Some(true) {
        cond_parts.push(if is_vi {
            "Có tệp đính kèm".to_string()
        } else {
            "Has attachments".to_string()
        });
    }
    let cond_str = if cond_parts.is_empty() {
        "Any mail".to_string()
    } else {
        cond_parts.join(" + ")
    };

    let mut act_parts = Vec::new();
    if let Some(folder_slug) = &rule.actions.move_to_folder {
        let folder_name = folders
            .iter()
            .find(|f| f.slug == *folder_slug || f.id == *folder_slug)
            .map(|f| f.name.as_str())
            .unwrap_or(folder_slug.as_str());
        act_parts.push(format!("Move to '{folder_name}'"));
    }
    if !rule.actions.apply_label_ids.is_empty() {
        let count = rule.actions.apply_label_ids.len();
        if count == 1 {
            let lbl = labels
                .iter()
                .find(|l| l.id == rule.actions.apply_label_ids[0])
                .map(|l| l.name.as_str())
                .unwrap_or("1 label");
            act_parts.push(format!("Label '{lbl}'"));
        } else {
            act_parts.push(format!("+ {count} labels"));
        }
    }
    if rule.actions.mark_read {
        act_parts.push("Mark Read".to_string());
    }
    if rule.actions.star {
        act_parts.push("Star".to_string());
    }

    if act_parts.is_empty() {
        cond_str
    } else {
        format!("{cond_str} → {}", act_parts.join(" + "))
    }
}

fn render_rule_editor_column(
    ui: &mut Ui,
    state: &mut SettingsModalState,
    ctx: &SettingsRenderCtx<'_>,
) {
    let t = ctx.theme;
    let is_vi = ctx.is_vi;
    let editor_key = state
        .editing_rule_id
        .clone()
        .unwrap_or_else(|| "__new_rule__".to_string());

    ui.container(
        Style::column()
            .w_fill()
            .h_fill()
            .bg(t.surface)
            .justify_between(),
    )
    .children(|ui| {
        ui.scroll()
            .w_fill()
            .h_fill()
            .scrollbar(Scrollbar::Hover)
            .children(|ui| {
                ui.key(("rule_editor_body", &editor_key), |ui| {
                    ui.column().w_fill().p(LG).gap(MD).children(|ui| {
                        // Rule Name + Enable Toggle + Delete
                        ui.row()
                            .w_fill()
                            .items_center()
                            .justify_between()
                            .gap(MD)
                            .children(|ui| {
                                ui.key("rule_name_input", |ui| {
                                    ui.text_input(&mut state.rule_name)
                                        .small()
                                        .w_fill()
                                        .placeholder(if is_vi {
                                            "Tên quy tắc..."
                                        } else {
                                            "Rule name..."
                                        });
                                });

                                ui.row().items_center().gap(SM).children(|ui| {
                                    ui.switch(
                                        &mut state.rule_enabled,
                                        if is_vi { "Bật" } else { "Enabled" },
                                    );

                                    if ui
                                        .button("")
                                        .icon(IconName::Trash)
                                        .icon_only()
                                        .tooltip(if is_vi {
                                            "Xóa quy tắc"
                                        } else {
                                            "Delete rule"
                                        })
                                        .ghost()
                                        .small()
                                        .disabled(state.editing_rule_id.is_none())
                                        .clicked()
                                    {
                                        if let Some(id) = state.editing_rule_id.take() {
                                            ctx.worker.send(AppCommand::DeleteRule(id));
                                            state.reset_rule_editor(ctx.rules);
                                        }
                                    }
                                });
                            });

                        // WHEN INCOMING MAIL MATCHES
                        ui.row()
                            .w_fill()
                            .items_center()
                            .justify_between()
                            .gap(SM)
                            .children(|ui| {
                                ui.text(if is_vi {
                                    "KHI THƯ ĐẾN KHỚP:"
                                } else {
                                    "WHEN INCOMING MAIL MATCHES:"
                                })
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);

                                ui.container(
                                    Style::row()
                                        .bg(t.surface_sidebar)
                                        .border(1.0, t.outline)
                                        .rounded(RADIUS_SM)
                                        .p(2.0)
                                        .gap(2.0),
                                )
                                .children(|ui| {
                                    render_match_mode_btn(
                                        ui,
                                        t,
                                        &mut state.rule_match_mode,
                                        RuleMatchMode::Any,
                                        if is_vi {
                                            "Bất kỳ (OR)"
                                        } else {
                                            "Any condition (OR)"
                                        },
                                    );
                                    render_match_mode_btn(
                                        ui,
                                        t,
                                        &mut state.rule_match_mode,
                                        RuleMatchMode::All,
                                        if is_vi {
                                            "Tất cả (AND)"
                                        } else {
                                            "All conditions (AND)"
                                        },
                                    );
                                });
                            });

                        // Condition 1: Sender / Domain List
                        ui.container(
                            Style::column()
                                .w_fill()
                                .bg(t.surface_sidebar)
                                .border(1.0, t.outline)
                                .rounded(RADIUS_DEFAULT)
                                .p(MD)
                                .gap(XS),
                        )
                        .children(|ui| {
                            ui.text(if is_vi {
                                "Danh sách Người gửi / Tên miền"
                            } else {
                                "Sender / Domain List"
                            })
                            .text_size(LABEL_SM)
                            .font_semibold()
                            .text_color(t.on_surface);

                            ui.key("rule_sender_textarea", |ui| {
                                ui.textarea(&mut state.rule_sender_list_text)
                                    .multiline(4)
                                    .max_rows(5)
                                    .mono()
                                    .w_fill()
                                    .placeholder("ketoan@huongvietgroup.com\n@partner-client.vn");
                            });

                            ui.text(if is_vi {
                                "Khớp địa chỉ email chính xác hoặc toàn bộ tên miền (@domain.com). Mỗi dòng một mục."
                            } else {
                                "Matches exact email addresses or entire domains (@domain.com). One entry per line."
                            })
                            .text_size(LABEL_SM)
                            .text_color(t.on_surface_muted);
                        });

                        // Condition 2: Subject contains + Has attachments
                        ui.container(
                            Style::row()
                                .w_fill()
                                .bg(t.surface)
                                .border(1.0, t.outline)
                                .rounded(RADIUS_DEFAULT)
                                .px(MD)
                                .py(SM)
                                .items_center()
                                .gap(MD),
                        )
                        .children(|ui| {
                            ui.text(if is_vi {
                                "Tiêu đề chứa"
                            } else {
                                "Subject contains"
                            })
                            .text_size(LABEL_SM)
                            .text_color(t.on_surface_muted);

                            ui.key("rule_subject_input", |ui| {
                                ui.text_input(&mut state.rule_subject_contains)
                                    .small()
                                    .w_fill()
                                    .placeholder(if is_vi {
                                        "Từ khóa tùy chọn..."
                                    } else {
                                        "Optional keyword..."
                                    });
                            });

                            ui.checkbox(
                                &mut state.rule_has_attachments,
                                if is_vi {
                                    "Có tệp đính kèm"
                                } else {
                                    "Has attachments"
                                },
                            );
                        });

                        // PERFORM THESE ACTIONS
                        ui.column().w_fill().gap(XS).children(|ui| {
                            ui.text(if is_vi {
                                "THỰC HIỆN CÁC HÀNH ĐỘNG:"
                            } else {
                                "PERFORM THESE ACTIONS:"
                            })
                            .text_size(LABEL_SM)
                            .text_color(t.on_surface_muted);

                            ui.container(
                                Style::column()
                                    .w_fill()
                                    .bg(t.surface)
                                    .border(1.0, t.outline)
                                    .rounded(RADIUS_DEFAULT)
                                    .p(MD)
                                    .gap(SM),
                            )
                            .children(|ui| {
                                // Move to folder
                                ui.row()
                                    .w_fill()
                                    .items_center()
                                    .justify_between()
                                    .gap(MD)
                                    .children(|ui| {
                                        ui.checkbox(
                                            &mut state.rule_move_enabled,
                                            if is_vi {
                                                "Chuyển vào thư mục:"
                                            } else {
                                                "Move to folder:"
                                            },
                                        );

                                        let mut folder_options: Vec<(String, String)> = vec![
                                            (FOLDER_INBOX.to_string(), "Inbox".to_string()),
                                            (FOLDER_ARCHIVE.to_string(), "Archive".to_string()),
                                            (FOLDER_TRASH.to_string(), "Trash".to_string()),
                                        ];
                                        for f in ctx.folders {
                                            if !folder_options.iter().any(|(s, _)| s == &f.slug) {
                                                folder_options
                                                    .push((f.slug.clone(), f.name.clone()));
                                            }
                                        }
                                        if !folder_options
                                            .iter()
                                            .any(|(s, _)| s == &state.rule_target_folder)
                                        {
                                            state.rule_target_folder = FOLDER_ARCHIVE.to_string();
                                        }

                                        ui.key("rule_folder_select", |ui| {
                                            ui.select(
                                                &mut state.rule_target_folder,
                                                &folder_options,
                                            )
                                            .small()
                                            .w(180.0);
                                        });
                                    });

                                // Apply labels
                                ui.row()
                                    .w_fill()
                                    .items_center()
                                    .justify_between()
                                    .gap(MD)
                                    .children(|ui| {
                                        ui.text(if is_vi {
                                            "Gắn nhãn:"
                                        } else {
                                            "Apply labels:"
                                        })
                                        .text_size(LABEL_SM)
                                        .text_color(t.on_surface);

                                        ui.row().items_center().gap(XS).children(|ui| {
                                            if ctx.labels.is_empty() {
                                                ui.text(if is_vi {
                                                    "Chưa có nhãn"
                                                } else {
                                                    "No labels"
                                                })
                                                .text_size(LABEL_SM)
                                                .text_color(t.on_surface_muted);
                                            } else {
                                                for label in ctx.labels {
                                                    let selected = state
                                                        .rule_label_ids
                                                        .contains(&label.id);
                                                    let dot_color = parse_hex_color(&label.color_hex)
                                                        .unwrap_or(t.primary);
                                                    let pill_bg = if selected {
                                                        dot_color.alpha(0.14)
                                                    } else {
                                                        t.surface
                                                    };
                                                    let pill_border = if selected {
                                                        dot_color
                                                    } else {
                                                        t.outline
                                                    };
                                                    let pill_fg = if selected {
                                                        t.on_surface
                                                    } else {
                                                        t.on_surface_muted
                                                    };

                                                    let ((), pill_resp) = ui
                                                        .container(
                                                            Style::row()
                                                                .bg(pill_bg)
                                                                .border(1.0, pill_border)
                                                                .rounded(RADIUS_SM)
                                                                .px(SM)
                                                                .py(XS)
                                                                .gap(XS)
                                                                .items_center(),
                                                        )
                                                        .children_with_response(|ui| {
                                                            ui.container(
                                                                Style::default()
                                                                    .w(8.0)
                                                                    .h(8.0)
                                                                    .rounded(RADIUS_FULL)
                                                                    .bg(dot_color),
                                                            );
                                                            ui.text(&label.name)
                                                                .text_size(LABEL_SM)
                                                                .text_color(pill_fg);
                                                        });

                                                    if pill_resp.clicked() {
                                                        if selected {
                                                            state
                                                                .rule_label_ids
                                                                .retain(|id| id != &label.id);
                                                        } else {
                                                            state
                                                                .rule_label_ids
                                                                .push(label.id.clone());
                                                        }
                                                    }
                                                }
                                            }
                                        });
                                    });

                                // Mark as read & Star message
                                ui.row().items_center().gap(XL).children(|ui| {
                                    ui.checkbox(
                                        &mut state.rule_mark_read,
                                        if is_vi {
                                            "Đánh dấu đã đọc"
                                        } else {
                                            "Mark as read"
                                        },
                                    );
                                    ui.checkbox(
                                        &mut state.rule_star,
                                        if is_vi { "Gắn sao" } else { "Star message" },
                                    );
                                });

                                ui.separator();

                                ui.checkbox(
                                    &mut state.rule_stop_processing,
                                    if is_vi {
                                        "Dừng xử lý các quy tắc tiếp theo"
                                    } else {
                                        "Stop processing subsequent rules"
                                    },
                                );
                            });
                        });
                    });
                });
            });

        // Editor Footer
        ui.container(
            Style::column()
                .w_fill()
                .bg(t.surface_sidebar),
        )
        .children(|ui| {
            ui.separator();
            ui.row()
                .w_fill()
                .h(48.0)
                .px(LG)
                .items_center()
                .justify_end()
                .gap(SM)
                .children(|ui| {
                    if ui
                        .button(if is_vi { "Hủy" } else { "Cancel" })
                        .small()
                        .clicked()
                    {
                        if let Some(id) = state.editing_rule_id.clone() {
                            if let Some(existing) = ctx.rules.iter().find(|r| r.id == id) {
                                state.load_rule_into_editor(existing);
                            }
                        } else {
                            state.reset_rule_editor(ctx.rules);
                        }
                        state.rules_banner = None;
                    }

                    if ui
                        .button(if is_vi {
                            "Lưu quy tắc"
                        } else {
                            "Save Rule"
                        })
                        .primary()
                        .small()
                        .clicked()
                    {
                        match state.build_rule_from_editor(ctx.rules) {
                            Ok(rule) => {
                                state.editing_rule_id = Some(rule.id.clone());
                                state.rules_banner = Some(StatusBanner::Info(format!(
                                    "Saved rule '{}'",
                                    rule.name
                                )));
                                ctx.worker.send(AppCommand::SaveRule(rule));
                            }
                            Err(msg) => {
                                state.rules_banner = Some(StatusBanner::Error(msg));
                            }
                        }
                    }
                });
        });
    });
}

fn render_match_mode_btn(
    ui: &mut Ui,
    t: &Theme,
    current: &mut RuleMatchMode,
    target: RuleMatchMode,
    label: &str,
) {
    let active = *current == target;
    let bg = if active {
        t.surface
    } else {
        t.surface_sidebar
    };
    let fg = if active {
        t.on_surface
    } else {
        t.on_surface_muted
    };

    let ((), resp) = ui
        .container(
            Style::row()
                .bg(bg)
                .when(active, |s| s.border(1.0, t.outline))
                .rounded(RADIUS_SM)
                .px(SM)
                .py(XS)
                .items_center(),
        )
        .children_with_response(|ui| {
            ui.text(label).text_size(LABEL_SM).text_color(fg);
        });

    if resp.clicked() {
        *current = target;
    }
}

fn render_folders_labels_tab(
    ui: &mut Ui,
    state: &mut SettingsModalState,
    ctx: &SettingsRenderCtx<'_>,
) {
    let t = ctx.theme;
    let is_vi = ctx.is_vi;

    // Header
    ui.container(
        Style::row()
            .w_fill()
            .px(XL)
            .py(LG)
            .items_center()
            .justify_between(),
    )
    .children(|ui| {
        ui.text(if is_vi {
            "Thư mục & Nhãn"
        } else {
            "Folders & Labels"
        })
        .text_size(HEADLINE_LG)
        .font_semibold()
        .text_color(t.on_surface);

        render_close_button(ui, state, is_vi);
    });

    ui.separator();

    ui.scroll()
        .w_fill()
        .h_fill()
        .scrollbar(Scrollbar::Hover)
        .children(|ui| {
            ui.column().w_fill().p(XL).gap(LG).children(|ui| {
                if let Some(banner) = &state.folders_banner {
                    render_status_banner(ui, t, banner);
                }

                // Custom Folders Card
                ui.container(
                    Style::column()
                        .w_fill()
                        .bg(t.surface)
                        .border(1.0, t.outline)
                        .rounded(RADIUS_DEFAULT)
                        .p(LG)
                        .gap(MD),
                )
                .children(|ui| {
                    ui.text(if is_vi { "Thư mục" } else { "Folders" })
                        .text_size(TITLE_SM)
                        .font_semibold()
                        .text_color(t.on_surface);

                    ui.row().w_fill().items_center().gap(SM).children(|ui| {
                        ui.key("new_folder_input", |ui| {
                            ui.text_input(&mut state.new_folder_name)
                                .small()
                                .w_fill()
                                .placeholder(if is_vi {
                                    "Tên thư mục mới..."
                                } else {
                                    "New folder name..."
                                });
                        });

                        if ui
                            .button(if is_vi {
                                "Tạo thư mục"
                            } else {
                                "Add Folder"
                            })
                            .icon(IconName::Plus)
                            .primary()
                            .small()
                            .clicked()
                        {
                            let name = state.new_folder_name.trim().to_string();
                            if name.is_empty() {
                                state.folders_banner = Some(StatusBanner::Error(
                                    "Folder name cannot be empty.".to_string(),
                                ));
                            } else {
                                ctx.worker.send(AppCommand::CreateFolder(name));
                                state.new_folder_name.clear();
                                state.folders_banner = None;
                            }
                        }
                    });

                    ui.column().w_fill().gap(XS).children(|ui| {
                        for folder in ctx.folders {
                            let is_renaming =
                                state.renaming_folder_id.as_deref() == Some(folder.id.as_str());
                            ui.container(
                                Style::row()
                                    .w_fill()
                                    .bg(t.surface_sidebar)
                                    .border(1.0, t.outline)
                                    .rounded(RADIUS_SM)
                                    .px(MD)
                                    .py(SM)
                                    .items_center()
                                    .justify_between()
                                    .gap(SM),
                            )
                            .children(|ui| {
                                if is_renaming {
                                    ui.row().w_fill().items_center().gap(SM).children(|ui| {
                                        ui.key(("rename_folder_input", &folder.id), |ui| {
                                            ui.text_input(&mut state.renaming_folder_name)
                                                .small()
                                                .w_fill();
                                        });
                                        if ui
                                            .button(if is_vi { "Lưu" } else { "Save" })
                                            .primary()
                                            .small()
                                            .clicked()
                                        {
                                            let trimmed =
                                                state.renaming_folder_name.trim().to_string();
                                            if !trimmed.is_empty() {
                                                ctx.worker.send(AppCommand::RenameFolder {
                                                    id: folder.id.clone(),
                                                    name: trimmed,
                                                });
                                            }
                                            state.renaming_folder_id = None;
                                        }
                                        if ui
                                            .button(if is_vi { "Hủy" } else { "Cancel" })
                                            .small()
                                            .clicked()
                                        {
                                            state.renaming_folder_id = None;
                                        }
                                    });
                                } else {
                                    ui.row().items_center().gap(SM).children(|ui| {
                                        ui.icon(IconName::Folder)
                                            .size(15.0)
                                            .text_color(t.on_surface_muted);
                                        ui.text(&folder.name)
                                            .text_size(LABEL_MD)
                                            .text_color(t.on_surface);
                                        if folder.is_system {
                                            ui.text(if is_vi { "Hệ thống" } else { "System" })
                                                .text_size(LABEL_SM)
                                                .text_color(t.on_surface_muted);
                                        }
                                    });

                                    ui.row().items_center().gap(SM).children(|ui| {
                                        ui.text(format!("{} msgs", folder.total_count))
                                            .text_size(MONO_SM)
                                            .text_color(t.on_surface_muted);

                                        if !folder.is_system {
                                            ui.key(("rename_folder_btn", &folder.id), |ui| {
                                                if ui
                                                    .button("")
                                                    .icon(IconName::Edit)
                                                    .icon_only()
                                                    .tooltip(if is_vi {
                                                        "Đổi tên thư mục"
                                                    } else {
                                                        "Rename folder"
                                                    })
                                                    .ghost()
                                                    .small()
                                                    .clicked()
                                                {
                                                    state.renaming_folder_id =
                                                        Some(folder.id.clone());
                                                    state.renaming_folder_name =
                                                        folder.name.clone();
                                                }
                                            });
                                            ui.key(("delete_folder_btn", &folder.id), |ui| {
                                                if ui
                                                    .button("")
                                                    .icon(IconName::Trash)
                                                    .icon_only()
                                                    .tooltip(if is_vi {
                                                        "Xóa thư mục"
                                                    } else {
                                                        "Delete folder"
                                                    })
                                                    .ghost()
                                                    .small()
                                                    .clicked()
                                                {
                                                    ctx.worker.send(AppCommand::DeleteFolder(
                                                        folder.id.clone(),
                                                    ));
                                                }
                                            });
                                        }
                                    });
                                }
                            });
                        }
                    });
                });

                // Labels Card
                ui.container(
                    Style::column()
                        .w_fill()
                        .bg(t.surface)
                        .border(1.0, t.outline)
                        .rounded(RADIUS_DEFAULT)
                        .p(LG)
                        .gap(MD),
                )
                .children(|ui| {
                    ui.text(if is_vi { "Nhãn" } else { "Labels" })
                        .text_size(TITLE_SM)
                        .font_semibold()
                        .text_color(t.on_surface);

                    ui.row().w_fill().items_center().gap(SM).children(|ui| {
                        ui.key("new_label_input", |ui| {
                            ui.text_input(&mut state.new_label_name)
                                .small()
                                .w_fill()
                                .placeholder(if is_vi {
                                    "Tên nhãn mới..."
                                } else {
                                    "New label name..."
                                });
                        });

                        ui.row().items_center().gap(XS).children(|ui| {
                            for hex in LABEL_PALETTE {
                                let color = parse_hex_color(hex).unwrap_or(t.primary);
                                let selected = state.new_label_color.eq_ignore_ascii_case(hex);
                                let ((), swatch_resp) = ui
                                    .container(
                                        Style::default()
                                            .w(20.0)
                                            .h(20.0)
                                            .rounded(RADIUS_FULL)
                                            .bg(color)
                                            .when(selected, |s| s.border(2.0, t.on_surface)),
                                    )
                                    .children_with_response(|_| {});
                                if swatch_resp.clicked() {
                                    state.new_label_color = hex.to_string();
                                }
                            }
                        });

                        if ui
                            .button(if is_vi { "Tạo nhãn" } else { "Add Label" })
                            .icon(IconName::Plus)
                            .primary()
                            .small()
                            .clicked()
                        {
                            let name = state.new_label_name.trim().to_string();
                            if name.is_empty() {
                                state.folders_banner = Some(StatusBanner::Error(
                                    "Label name cannot be empty.".to_string(),
                                ));
                            } else {
                                ctx.worker.send(AppCommand::CreateLabel {
                                    name,
                                    color_hex: state.new_label_color.clone(),
                                });
                                state.new_label_name.clear();
                                state.folders_banner = None;
                            }
                        }
                    });

                    ui.column().w_fill().gap(XS).children(|ui| {
                        if ctx.labels.is_empty() {
                            ui.text(if is_vi {
                                "Chưa có nhãn nào."
                            } else {
                                "No labels created yet."
                            })
                            .text_size(BODY_SM)
                            .text_color(t.on_surface_muted);
                        } else {
                            for label in ctx.labels {
                                let dot_color =
                                    parse_hex_color(&label.color_hex).unwrap_or(t.primary);
                                ui.container(
                                    Style::row()
                                        .w_fill()
                                        .bg(t.surface_sidebar)
                                        .border(1.0, t.outline)
                                        .rounded(RADIUS_SM)
                                        .px(MD)
                                        .py(SM)
                                        .items_center()
                                        .justify_between()
                                        .gap(SM),
                                )
                                .children(|ui| {
                                    ui.row().items_center().gap(SM).children(|ui| {
                                        ui.container(
                                            Style::default()
                                                .w(10.0)
                                                .h(10.0)
                                                .rounded(RADIUS_FULL)
                                                .bg(dot_color),
                                        );
                                        ui.text(&label.name)
                                            .text_size(LABEL_MD)
                                            .text_color(t.on_surface);
                                    });

                                    ui.row().items_center().gap(SM).children(|ui| {
                                        ui.text(format!("{} msgs", label.message_count))
                                            .text_size(MONO_SM)
                                            .text_color(t.on_surface_muted);

                                        ui.key(("delete_label_btn", &label.id), |ui| {
                                            if ui
                                                .button("")
                                                .icon(IconName::Trash)
                                                .icon_only()
                                                .tooltip(if is_vi {
                                                    "Xóa nhãn"
                                                } else {
                                                    "Delete label"
                                                })
                                                .ghost()
                                                .small()
                                                .clicked()
                                            {
                                                ctx.worker
                                                    .send(AppCommand::DeleteLabel(label.id.clone()));
                                            }
                                        });
                                    });
                                });
                            }
                        }
                    });
                });
            });
        });
}

fn render_general_tab(ui: &mut Ui, state: &mut SettingsModalState, ctx: &SettingsRenderCtx<'_>) {
    let t = ctx.theme;
    let is_vi = ctx.is_vi;

    // Header
    ui.container(
        Style::row()
            .w_fill()
            .px(XL)
            .py(LG)
            .items_center()
            .justify_between(),
    )
    .children(|ui| {
        ui.text(if is_vi { "Chung" } else { "General" })
            .text_size(HEADLINE_LG)
            .font_semibold()
            .text_color(t.on_surface);

        render_close_button(ui, state, is_vi);
    });

    ui.separator();

    ui.column().w_fill().p(XL).gap(LG).children(|ui| {
        render_general_info_card(
            ui,
            t,
            if is_vi {
                "Giao diện & Ngôn ngữ"
            } else {
                "Appearance & Language"
            },
            &format!(
                "{}: {}  ·  {}: {}",
                if is_vi { "Chủ đề" } else { "Theme" },
                if t.is_dark { "Dark" } else { "Light" },
                if is_vi { "Ngôn ngữ" } else { "Language" },
                if is_vi { "Tiếng Việt" } else { "English" }
            ),
        );

        render_general_info_card(
            ui,
            t,
            if is_vi {
                "An toàn POP3 cục bộ"
            } else {
                "Local-First POP3 Safety"
            },
            if is_vi {
                "Lệnh DELE bị vô hiệu hóa hoàn toàn — SnapMail chỉ đọc thư mới và không bao giờ xóa thư trên máy chủ POP3."
            } else {
                "DELE command is strictly disabled — SnapMail fetches messages read-only and never deletes mail from your POP3 server."
            },
        );

        let data_dir = std::env::var("SNAPMAIL_DATA_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "./data".to_string());
        render_general_info_card(
            ui,
            t,
            if is_vi {
                "Lưu trữ dữ liệu"
            } else {
                "Local Data Store"
            },
            &format!("SQLite WAL + FTS5 + SHA-256 .eml blobs ({data_dir})"),
        );
    });
}

fn render_general_info_card(ui: &mut Ui, t: &Theme, title: &str, body: &str) {
    ui.container(
        Style::column()
            .w_fill()
            .bg(t.surface)
            .border(1.0, t.outline)
            .rounded(RADIUS_DEFAULT)
            .p(LG)
            .gap(XS),
    )
    .children(|ui| {
        ui.text(title)
            .text_size(TITLE_SM)
            .font_semibold()
            .text_color(t.on_surface);
        ui.text(body)
            .text_size(BODY_SM)
            .text_color(t.on_surface_muted);
    });
}

fn parse_hex_color(raw: &str) -> Option<Color> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() != 6 {
        return None;
    }
    u32::from_str_radix(hex, 16).ok().map(Color::hex)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_sender_list_handles_multiline_commas_and_blanks() {
        let raw = "  ketoan@huongvietgroup.com, \n\n @partner-client.vn \r\n billing@vendor.com , ";
        let parsed = parse_sender_list(raw);
        assert_eq!(
            parsed,
            vec![
                "ketoan@huongvietgroup.com",
                "@partner-client.vn",
                "billing@vendor.com",
            ]
        );
    }

    #[test]
    fn open_new_rule_for_sender_prefills_name_and_sender_list() {
        let mut state = SettingsModalState::new();
        state.open_new_rule_for_sender("  vip@client.vn  ");
        assert!(state.is_open);
        assert_eq!(state.active_tab, SettingsTab::MailRules);
        assert_eq!(state.rule_name, "Rule for vip@client.vn");
        assert_eq!(state.rule_sender_list_text, "vip@client.vn");
        assert!(state.editing_rule_id.is_none());
    }

    #[test]
    fn account_settings_form_validation_catches_invalid_inputs() {
        let mut state = SettingsModalState::new();
        state.email = "invalid-email".to_string();
        state.pop3_host = "mail.example.com".to_string();
        state.pop3_port_str = "995".to_string();
        state.smtp_host = "smtp.example.com".to_string();
        state.smtp_port_str = "465".to_string();
        assert!(state.validate_account_form(false).is_err());

        state.email = "user@example.com".to_string();
        state.pop3_host = "   ".to_string();
        assert!(state.validate_account_form(false).is_err());

        state.pop3_host = "mail.example.com".to_string();
        state.pop3_port_str = "99999".to_string();
        assert!(state.validate_account_form(false).is_err());

        state.pop3_port_str = "0".to_string();
        assert!(state.validate_account_form(false).is_err());

        state.pop3_port_str = "995".to_string();
        let valid = state
            .validate_account_form(false)
            .expect("valid form should pass");
        assert_eq!(valid.email, "user@example.com");
        assert_eq!(valid.pop3_port, 995);
        assert_eq!(valid.smtp_port, 465);
    }
}
