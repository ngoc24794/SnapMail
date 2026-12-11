use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::OnceLock;

use cpui::{Color, IconName, Key, Shortcut, Style, Ui, Waker};
use snapmail_core::OutgoingAttachment;

use crate::icons::SoftIcons;
use crate::theme::{
    Theme, LABEL_SM, LG, MD, RADIUS_FULL, RADIUS_LG, RADIUS_MD, RADIUS_SM, RADIUS_XL, SM,
    TITLE_MD, XS,
};
use crate::ui::Lang;

static SOFT_ICONS: OnceLock<SoftIcons> = OnceLock::new();

fn soft_icons() -> &'static SoftIcons {
    SOFT_ICONS.get_or_init(SoftIcons::load)
}

#[derive(Debug, Clone)]
pub struct ComposeModalState {
    pub draft_id: Option<String>,
    pub account_id: String,
    pub reply_to_message_id: Option<String>,
    pub mode: String,
    pub to_addrs: String,
    pub cc_addrs: String,
    pub bcc_addrs: String,
    pub show_cc: bool,
    pub show_bcc: bool,
    pub subject: String,
    pub body: String,
    pub attachments: Vec<OutgoingAttachment>,
    pub attachment_paths: Vec<String>,
    pub status: Option<(bool, String)>,
}

impl ComposeModalState {
    pub fn new(account_id: String) -> Self {
        Self {
            draft_id: None,
            account_id,
            reply_to_message_id: None,
            mode: "compose".to_string(),
            to_addrs: String::new(),
            cc_addrs: String::new(),
            bcc_addrs: String::new(),
            show_cc: false,
            show_bcc: false,
            subject: String::new(),
            body: String::new(),
            attachments: Vec::new(),
            attachment_paths: Vec::new(),
            status: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposeModalAction {
    None,
    Close,
    Send,
    SaveDraft,
    Discard,
    PickFiles,
}

pub fn format_attachment_size(bytes: usize) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{} KB", (bytes + 512) / 1024)
    } else {
        format!("{bytes} B")
    }
}

pub fn guess_mime_type(filename: &str) -> &'static str {
    let ext = filename
        .rsplit('.')
        .next()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "txt" | "log" => "text/plain; charset=utf-8",
        "md" => "text/markdown; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "json" => "application/json",
        "html" | "htm" => "text/html; charset=utf-8",
        "zip" => "application/zip",
        "gz" => "application/gzip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "eml" => "message/rfc822",
        _ => "application/octet-stream",
    }
}

pub fn load_outgoing_attachments_with_paths(
    paths: &[PathBuf],
) -> (Vec<(OutgoingAttachment, String)>, Vec<String>) {
    let mut loaded = Vec::new();
    let mut errors = Vec::new();
    for path in paths {
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("attachment.bin")
            .to_string();
        match fs::read(path) {
            Ok(bytes) => {
                let content_type = guess_mime_type(&filename).to_string();
                loaded.push((
                    OutgoingAttachment {
                        filename,
                        content_type,
                        bytes,
                    },
                    path.to_string_lossy().to_string(),
                ));
            }
            Err(err) => {
                errors.push(format!("{filename}: {err}"));
            }
        }
    }
    (loaded, errors)
}

pub fn load_outgoing_attachments(paths: &[PathBuf]) -> (Vec<OutgoingAttachment>, Vec<String>) {
    let (with_paths, errors) = load_outgoing_attachments_with_paths(paths);
    let loaded = with_paths.into_iter().map(|(att, _)| att).collect();
    (loaded, errors)
}

pub fn spawn_pick_files_dialog(waker: Waker) -> Receiver<Vec<PathBuf>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("snapmail-file-picker".into())
        .spawn(move || {
            let paths = rfd::FileDialog::new().pick_files().unwrap_or_default();
            let _ = tx.send(paths);
            waker.wake();
        })
        .expect("spawn file picker thread");
    rx
}

pub fn spawn_save_file_dialog(default_name: String, waker: Waker) -> Receiver<Option<PathBuf>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("snapmail-save-dialog".into())
        .spawn(move || {
            let path = rfd::FileDialog::new()
                .set_file_name(&default_name)
                .save_file();
            let _ = tx.send(path);
            waker.wake();
        })
        .expect("spawn save file dialog thread");
    rx
}

fn attachment_badge_style(t: Theme, filename: &str) -> (&'static str, Color, Color) {
    let ext = filename
        .rsplit('.')
        .next()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "pdf" => ("PDF", t.badge_pdf_bg, t.badge_pdf_fg),
        "xls" | "xlsx" => ("XLS", t.badge_xls_bg, t.badge_xls_fg),
        "csv" => ("CSV", t.badge_xls_bg, t.badge_xls_fg),
        "doc" | "docx" => ("DOC", t.badge_doc_bg, t.badge_doc_fg),
        "txt" | "md" | "log" | "rtf" => ("TXT", t.badge_doc_bg, t.badge_doc_fg),
        _ => ("FILE", t.badge_generic_bg, t.badge_generic_fg),
    }
}

fn glass_divider(ui: &mut Ui<'_>, t: Theme) {
    ui.container(Style::row().w_fill().h(1.0).bg(t.glass_border_subtle));
}

fn field_label(ui: &mut Ui<'_>, t: Theme, text: &str) {
    ui.container(Style::row().w(56.0).justify_end().items_center())
        .children(|ui| {
            ui.text(text)
                .text_size(12.0)
                .font_medium()
                .text_color(t.on_surface_muted);
        });
}

pub fn render_compose_modal(
    ui: &mut Ui<'_>,
    t: Theme,
    lang: Lang,
    account_email: &str,
    state: &mut ComposeModalState,
    is_sending: bool,
) -> ComposeModalAction {
    let mut action = ComposeModalAction::None;

    if ui.shortcut_pressed(Shortcut::new(Key::Enter).ctrl())
        || ui.shortcut_pressed(Shortcut::command(Key::Enter))
    {
        if !is_sending {
            return ComposeModalAction::Send;
        }
    } else if ui.take_key(Key::Escape) {
        return ComposeModalAction::Close;
    }

    let (win_w, win_h) = ui.window_size();
    let modal_w = 740.0_f32.min(win_w - 48.0).max(460.0);
    let modal_h = 600.0_f32.min(win_h - 48.0).max(420.0);

    let title = match lang {
        Lang::En => "New Message",
        Lang::Vi => "Soạn thư mới",
    };
    let close_tip = match lang {
        Lang::En => "Close compose dialog",
        Lang::Vi => "Đóng hộp thoại soạn thư",
    };
    let to_label = match lang {
        Lang::En => "To",
        Lang::Vi => "Đến",
    };
    let subj_label = match lang {
        Lang::En => "Subject",
        Lang::Vi => "Tiêu đề",
    };
    let to_placeholder = match lang {
        Lang::En => "recipient@example.com, ...",
        Lang::Vi => "nguoinhan@example.com, ...",
    };
    let subj_placeholder = match lang {
        Lang::En => "Add a subject...",
        Lang::Vi => "Nhập tiêu đề...",
    };
    let body_placeholder = match lang {
        Lang::En => "Write your message...",
        Lang::Vi => "Nhập nội dung thư...",
    };
    let attach_label = match lang {
        Lang::En => "Attach Files",
        Lang::Vi => "Đính kèm tệp",
    };
    let send_label = match (is_sending, lang) {
        (true, Lang::En) => "Sending...",
        (true, Lang::Vi) => "Đang gửi...",
        (false, Lang::En) => "Send",
        (false, Lang::Vi) => "Gửi",
    };
    let save_draft_label = match lang {
        Lang::En => "Save Draft",
        Lang::Vi => "Lưu nháp",
    };
    let discard_label = match lang {
        Lang::En => "Discard",
        Lang::Vi => "Hủy bỏ",
    };
    let ready_label = match lang {
        Lang::En => "Draft ready",
        Lang::Vi => "Sẵn sàng soạn thư",
    };

    let show_cc_row = state.show_cc || !state.cc_addrs.trim().is_empty();
    let show_bcc_row = state.show_bcc || !state.bcc_addrs.trim().is_empty();
    let has_error = matches!(state.status, Some((true, _)));

    let mut remove_att_idx: Option<usize> = None;

    ui.container(
        Style::column()
            .absolute()
            .top(0.0)
            .left(0.0)
            .w(win_w)
            .h(win_h)
            .bg(t.scrim)
            .items_center()
            .justify_center(),
    )
    .children(|ui| {
        // Outer floating glassmorphic modal shell
        ui.container(
            Style::column()
                .w(modal_w)
                .h(modal_h)
                .bg(t.modal_surface)
                .border(1.0, t.modal_border)
                .rounded(RADIUS_XL)
                .p(1.0)
                .overflow_hidden(),
        )
        .children(|ui| {
            // Inner rounded container so header/footer never paint over outer corners
            ui.container(
                Style::column()
                    .w_fill()
                    .h_fill()
                    .rounded(RADIUS_XL - 1.0)
                    .overflow_hidden(),
            )
            .children(|ui| {
                // 1. Frosted Modal Header
                ui.container(
                    Style::row()
                        .w_fill()
                        .bg(t.modal_sidebar)
                        .rounded_t(RADIUS_XL - 1.0)
                        .px(LG)
                        .py(MD)
                        .items_center()
                        .justify_between()
                        .gap(MD),
                )
                .children(|ui| {
                    // Left: Soft 3D icon badge + title + sender email pill
                    ui.row().items_center().gap(SM).children(|ui| {
                        let icons = soft_icons();
                        ui.container(
                            Style::row()
                                .size(26.0, 26.0)
                                .rounded(8.0)
                                .bg(t.compose_btn_bg)
                                .items_center()
                                .justify_center(),
                        )
                        .children(|ui| {
                            if let Some(bmp) = icons.compose_plus.as_ref().or(icons.sent.as_ref()) {
                                ui.image(bmp).size(18.0, 18.0).alt("Compose");
                            } else {
                                ui.icon(IconName::Send).size(14).text_color(t.on_primary);
                            }
                        });

                        ui.text(title)
                            .text_size(TITLE_MD)
                            .font_semibold()
                            .text_color(t.on_surface);

                        ui.container(
                            Style::row()
                                .bg(t.glass_pill)
                                .border(1.0, t.glass_border_subtle)
                                .rounded(RADIUS_FULL)
                                .px(SM)
                                .py(3.0)
                                .gap(6.0)
                                .items_center(),
                        )
                        .children(|ui| {
                            ui.container(
                                Style::row()
                                    .size(6.0, 6.0)
                                    .rounded(RADIUS_FULL)
                                    .bg(t.primary),
                            );
                            ui.text(account_email)
                                .text_size(11.0)
                                .mono()
                                .text_color(t.on_surface_muted);
                        });
                    });

                    // Right: non-error status text + circular frosted Close pill button
                    ui.row().items_center().gap(SM).children(|ui| {
                        match state.status {
                            Some((false, ref msg)) => {
                                ui.text(msg)
                                    .text_size(11.0)
                                    .text_color(t.on_surface_muted)
                                    .tabular_nums(true);
                            }
                            None => {
                                ui.text(ready_label)
                                    .text_size(11.0)
                                    .text_color(t.on_surface_muted);
                            }
                            Some((true, _)) => {}
                        }

                        ui.container(
                            Style::row()
                                .size(28.0, 28.0)
                                .rounded(RADIUS_FULL)
                                .bg(t.glass_pill)
                                .border(1.0, t.glass_border_subtle)
                                .items_center()
                                .justify_center(),
                        )
                        .children(|ui| {
                            if ui
                                .button("")
                                .icon(IconName::Close)
                                .icon_only()
                                .tooltip(close_tip)
                                .ghost()
                                .small()
                                .clicked()
                            {
                                action = ComposeModalAction::Close;
                            }
                        });
                    });
                });

                glass_divider(ui, t);

                // Main content stack
                let error_h = if has_error { 44.0 } else { 0.0 };
                let fields_card_h = 78.0
                    + if show_cc_row { 39.0 } else { 0.0 }
                    + if show_bcc_row { 39.0 } else { 0.0 };
                let att_strip_h = if state.attachments.is_empty() {
                    0.0
                } else {
                    60.0
                };
                // Header ~54 + Footer ~60 + inner vertical padding/gaps
                let body_h = (modal_h - 54.0 - 60.0 - error_h - fields_card_h - att_strip_h - 44.0)
                    .max(120.0);

                ui.container(
                    Style::column()
                        .w_fill()
                        .h_fill()
                        .px(LG)
                        .py(MD)
                        .gap(SM),
                )
                .children(|ui| {
                    // Error / Validation Banner
                    if let Some((true, ref msg)) = state.status {
                        ui.container(
                            Style::row()
                                .w_fill()
                                .bg(t.danger_hover_bg)
                                .border(1.0, t.danger_text)
                                .rounded(RADIUS_LG)
                                .px(MD)
                                .py(SM)
                                .items_center()
                                .gap(SM),
                        )
                        .children(|ui| {
                            ui.text(msg)
                                .text_size(LABEL_SM)
                                .font_medium()
                                .text_color(t.danger_text)
                                .tabular_nums(true);
                        });
                    }

                    // 2. Header Input Fields Card (To, Cc, Bcc, Subject)
                    ui.container(
                        Style::column()
                            .w_fill()
                            .h(fields_card_h)
                            .bg(t.modal_card_bg)
                            .border(1.0, t.glass_border_subtle)
                            .rounded(RADIUS_LG)
                            .overflow_hidden(),
                    )
                    .children(|ui| {
                        // To row + Cc/Bcc toggles
                        ui.container(
                            Style::row()
                                .w_fill()
                                .h(38.0)
                                .px(MD)
                                .items_center()
                                .justify_between()
                                .gap(SM),
                        )
                        .children(|ui| {
                            ui.row().w_fill().items_center().gap(MD).children(|ui| {
                                field_label(ui, t, to_label);
                                ui.text_input(&mut state.to_addrs)
                                    .unframed()
                                    .w_fill()
                                    .placeholder(to_placeholder);
                            });

                            ui.row().items_center().gap(XS).children(|ui| {
                                let cc_btn = ui.button("Cc").small();
                                if if state.show_cc {
                                    cc_btn.outline().clicked()
                                } else {
                                    cc_btn.ghost().clicked()
                                } {
                                    state.show_cc = !state.show_cc;
                                }

                                let bcc_btn = ui.button("Bcc").small();
                                if if state.show_bcc {
                                    bcc_btn.outline().clicked()
                                } else {
                                    bcc_btn.ghost().clicked()
                                } {
                                    state.show_bcc = !state.show_bcc;
                                }
                            });
                        });

                        if show_cc_row {
                            glass_divider(ui, t);
                            ui.container(
                                Style::row()
                                    .w_fill()
                                    .h(38.0)
                                    .px(MD)
                                    .items_center()
                                    .gap(MD),
                            )
                            .children(|ui| {
                                field_label(ui, t, "Cc");
                                ui.text_input(&mut state.cc_addrs)
                                    .unframed()
                                    .w_fill()
                                    .placeholder(to_placeholder);
                            });
                        }

                        if show_bcc_row {
                            glass_divider(ui, t);
                            ui.container(
                                Style::row()
                                    .w_fill()
                                    .h(38.0)
                                    .px(MD)
                                    .items_center()
                                    .gap(MD),
                            )
                            .children(|ui| {
                                field_label(ui, t, "Bcc");
                                ui.text_input(&mut state.bcc_addrs)
                                    .unframed()
                                    .w_fill()
                                    .placeholder(to_placeholder);
                            });
                        }

                        glass_divider(ui, t);

                        // Subject row
                        ui.container(
                            Style::row()
                                .w_fill()
                                .h(38.0)
                                .px(MD)
                                .items_center()
                                .gap(MD),
                        )
                        .children(|ui| {
                            field_label(ui, t, subj_label);
                            ui.text_input(&mut state.subject)
                                .unframed()
                                .w_fill()
                                .placeholder(subj_placeholder);
                        });
                    });

                    // 3. Tactile Glass Attachment Chips (shown when attachments exist)
                    if !state.attachments.is_empty() {
                        ui.row().w_fill().items_center().gap(SM).flex_wrap().children(|ui| {
                            for (idx, att) in state.attachments.iter().enumerate() {
                                let size_str = format_attachment_size(att.bytes.len());
                                let (badge_tag, badge_bg, badge_fg) =
                                    attachment_badge_style(t, &att.filename);

                                ui.container(
                                    Style::row()
                                        .bg(t.card_idle_bg)
                                        .border(1.0, t.card_idle_border)
                                        .rounded(RADIUS_LG)
                                        .px(10.0)
                                        .py(6.0)
                                        .gap(8.0)
                                        .items_center(),
                                )
                                .children(|ui| {
                                    // Colored 26x26 extension badge
                                    ui.container(
                                        Style::row()
                                            .size(26.0, 26.0)
                                            .rounded(RADIUS_MD)
                                            .bg(badge_bg)
                                            .items_center()
                                            .justify_center(),
                                    )
                                    .children(|ui| {
                                        ui.text(badge_tag)
                                            .text_size(9.0)
                                            .font_bold()
                                            .text_color(badge_fg);
                                    });

                                    // Filename + mono size
                                    ui.column().gap(1.0).children(|ui| {
                                        ui.text(&att.filename)
                                            .text_size(12.0)
                                            .font_semibold()
                                            .text_color(t.on_surface);
                                        ui.text(size_str)
                                            .text_size(11.0)
                                            .mono()
                                            .text_color(t.on_surface_muted)
                                            .tabular_nums(true);
                                    });

                                    // Crisp remove x button
                                    let ((), remove_resp) = ui
                                        .container(
                                            Style::row()
                                                .size(20.0, 20.0)
                                                .rounded(RADIUS_FULL)
                                                .items_center()
                                                .justify_center(),
                                        )
                                        .children_with_response(|ui| {
                                            ui.text("×")
                                                .text_size(14.0)
                                                .font_semibold()
                                                .text_color(t.danger_text);
                                        });
                                    if remove_resp.clicked() {
                                        remove_att_idx = Some(idx);
                                    }
                                });
                            }
                        });
                    }

                    // 4. Spacious Body Editor
                    ui.container(
                        Style::column()
                            .w_fill()
                            .h(body_h)
                            .bg(t.modal_card_bg)
                            .border(1.0, t.glass_border_subtle)
                            .rounded(RADIUS_LG)
                            .p(SM),
                    )
                    .children(|ui| {
                        ui.textarea(&mut state.body)
                            .unframed()
                            .multiline(10)
                            .max_rows(16)
                            .w_fill()
                            .placeholder(body_placeholder);
                    });
                });

                glass_divider(ui, t);

                // 5. Frosted Footer Action Bar
                ui.container(
                    Style::row()
                        .w_fill()
                        .bg(t.modal_sidebar)
                        .rounded_b(RADIUS_XL - 1.0)
                        .px(LG)
                        .py(MD)
                        .items_center()
                        .justify_between()
                        .gap(SM),
                )
                .children(|ui| {
                    // Left: Attach Files frosted glass pill + count badge
                    let ((), attach_resp) = ui
                        .container(
                            Style::row()
                                .h(34.0)
                                .bg(t.glass_pill)
                                .border(1.0, t.glass_border)
                                .rounded(RADIUS_LG)
                                .px(MD)
                                .gap(6.0)
                                .items_center(),
                        )
                        .children_with_response(|ui| {
                            ui.icon(IconName::Paperclip)
                                .size(13)
                                .text_color(t.on_surface_muted);
                            ui.text(attach_label)
                                .text_size(LABEL_SM)
                                .font_medium()
                                .text_color(t.on_surface);
                            if !state.attachments.is_empty() {
                                ui.container(
                                    Style::row()
                                        .bg(t.primary_tint)
                                        .rounded(RADIUS_FULL)
                                        .px(6.0)
                                        .py(1.0)
                                        .items_center()
                                        .justify_center(),
                                )
                                .children(|ui| {
                                    ui.text(format!("{}", state.attachments.len()))
                                        .text_size(11.0)
                                        .font_semibold()
                                        .text_color(t.on_primary_tint)
                                        .tabular_nums(true);
                                });
                            }
                        });
                    if attach_resp.clicked() {
                        action = ComposeModalAction::PickFiles;
                    }

                    // Right: Discard + Save Draft + Luminous Indigo Send CTA
                    ui.row().items_center().gap(SM).children(|ui| {
                        let ((), discard_resp) = ui
                            .container(
                                Style::row()
                                    .h(34.0)
                                    .rounded(RADIUS_LG)
                                    .px(MD)
                                    .gap(5.0)
                                    .items_center(),
                            )
                            .children_with_response(|ui| {
                                ui.icon(IconName::Trash)
                                    .size(13)
                                    .text_color(t.danger_text);
                                ui.text(discard_label)
                                    .text_size(LABEL_SM)
                                    .font_medium()
                                    .text_color(t.danger_text);
                            });
                        if discard_resp.clicked() {
                            action = ComposeModalAction::Discard;
                        }

                        let ((), draft_resp) = ui
                            .container(
                                Style::row()
                                    .h(34.0)
                                    .bg(t.glass_pill)
                                    .border(1.0, t.glass_border)
                                    .rounded(RADIUS_LG)
                                    .px(MD)
                                    .items_center(),
                            )
                            .children_with_response(|ui| {
                                ui.text(save_draft_label)
                                    .text_size(LABEL_SM)
                                    .font_medium()
                                    .text_color(t.on_surface);
                            });
                        if draft_resp.clicked() {
                            action = ComposeModalAction::SaveDraft;
                        }

                        let send_bg = if is_sending {
                            t.compose_btn_hover
                        } else {
                            t.compose_btn_bg
                        };
                        let ((), send_resp) = ui
                            .container(
                                Style::row()
                                    .h(34.0)
                                    .bg(send_bg)
                                    .rounded(RADIUS_LG)
                                    .px(14.0)
                                    .gap(8.0)
                                    .items_center(),
                            )
                            .children_with_response(|ui| {
                                ui.icon(IconName::Send)
                                    .size(13)
                                    .text_color(t.on_primary);
                                ui.text(send_label)
                                    .text_size(LABEL_SM)
                                    .font_semibold()
                                    .text_color(t.on_primary);
                                if !is_sending {
                                    ui.container(
                                        Style::row()
                                            .bg(t.compose_kbd_bg)
                                            .rounded(RADIUS_SM)
                                            .px(6.0)
                                            .py(2.0)
                                            .items_center(),
                                    )
                                    .children(|ui| {
                                        ui.text("Ctrl+↵")
                                            .text_size(10.0)
                                            .mono()
                                            .text_color(t.on_primary);
                                    });
                                }
                            });
                        if send_resp.clicked() && !is_sending {
                            action = ComposeModalAction::Send;
                        }
                    });
                });
            });
        });
    });

    if let Some(idx) = remove_att_idx {
        if idx < state.attachments.len() {
            state.attachments.remove(idx);
        }
        if idx < state.attachment_paths.len() {
            state.attachment_paths.remove(idx);
        }
    }

    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_attachment_size_formats_bytes_kb_and_mb() {
        assert_eq!(format_attachment_size(0), "0 B");
        assert_eq!(format_attachment_size(512), "512 B");
        assert_eq!(format_attachment_size(1024), "1 KB");
        assert_eq!(format_attachment_size(430_080), "420 KB");
        assert_eq!(format_attachment_size(1_887_437), "1.8 MB");
    }

    #[test]
    fn guess_mime_type_maps_common_extensions_and_falls_back() {
        assert_eq!(guess_mime_type("proposal-v2.pdf"), "application/pdf");
        assert_eq!(guess_mime_type("ARCH.PNG"), "image/png");
        assert_eq!(guess_mime_type("photo.jpeg"), "image/jpeg");
        assert_eq!(
            guess_mime_type("report.xlsx"),
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        );
        assert_eq!(guess_mime_type("notes.txt"), "text/plain; charset=utf-8");
        assert_eq!(guess_mime_type("bundle.zip"), "application/zip");
        assert_eq!(guess_mime_type("unknown.xyz"), "application/octet-stream");
        assert_eq!(guess_mime_type("noext"), "application/octet-stream");
    }
}
