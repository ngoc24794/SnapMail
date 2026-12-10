use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use cpui::{Color, IconName, Key, Shortcut, Style, Ui, Waker};
use snapmail_core::OutgoingAttachment;

use crate::theme::{
    Theme, LABEL_MD, LABEL_SM, LG, MD, MONO_SM, RADIUS_DEFAULT, RADIUS_FULL, RADIUS_MD,
    RADIUS_SM, SM, TITLE_MD, XS,
};
use crate::ui::Lang;

#[derive(Debug, Clone)]
pub struct ComposeModalState {
    pub draft_id: Option<String>,
    pub account_id: String,
    pub to_addrs: String,
    pub cc_addrs: String,
    pub bcc_addrs: String,
    pub show_cc: bool,
    pub show_bcc: bool,
    pub subject: String,
    pub body: String,
    pub attachments: Vec<OutgoingAttachment>,
    pub status: Option<(bool, String)>,
}

impl ComposeModalState {
    pub fn new(account_id: String) -> Self {
        Self {
            draft_id: None,
            account_id,
            to_addrs: String::new(),
            cc_addrs: String::new(),
            bcc_addrs: String::new(),
            show_cc: false,
            show_bcc: false,
            subject: String::new(),
            body: String::new(),
            attachments: Vec::new(),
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

pub fn load_outgoing_attachments(paths: &[PathBuf]) -> (Vec<OutgoingAttachment>, Vec<String>) {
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
                loaded.push(OutgoingAttachment {
                    filename,
                    content_type,
                    bytes,
                });
            }
            Err(err) => {
                errors.push(format!("{filename}: {err}"));
            }
        }
    }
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
    let modal_w = 720.0_f32.min(win_w - 48.0).max(420.0);
    let modal_h = 580.0_f32.min(win_h - 48.0).max(400.0);
    let scrim = Color::hex(0x0F172A).alpha(if t.is_dark { 0.55 } else { 0.35 });

    let title = match lang {
        Lang::En => "New Message",
        Lang::Vi => "Soạn thư mới",
    };
    let close_tip = match lang {
        Lang::En => "Close compose dialog",
        Lang::Vi => "Đóng hộp thoại soạn thư",
    };
    let from_label = match lang {
        Lang::En => "From",
        Lang::Vi => "Từ",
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
        Lang::En => "+ Attach files",
        Lang::Vi => "+ Đính kèm tệp",
    };
    let remove_att_tip = match lang {
        Lang::En => "Remove attachment",
        Lang::Vi => "Xóa tệp đính kèm",
    };
    let send_label = match lang {
        Lang::En => "Send Ctrl+↵",
        Lang::Vi => "Gửi Ctrl+↵",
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

    let mut remove_att_idx: Option<usize> = None;

    ui.container(
        Style::column()
            .absolute()
            .top(0.0)
            .left(0.0)
            .w(win_w)
            .h(win_h)
            .bg(scrim)
            .items_center()
            .justify_center(),
    )
    .children(|ui| {
        ui.container(
            Style::column()
                .w(modal_w)
                .h(modal_h)
                .bg(t.surface)
                .border(1.0, t.outline_strong)
                .rounded(RADIUS_MD)
                .p(1.0)
                .overflow_hidden(),
        )
        .children(|ui| {
            // Header bar (44px)
            ui.container(
                Style::row()
                    .w_fill()
                    .h(44.0)
                    .bg(t.surface_sidebar)
                    .rounded_t(RADIUS_MD - 1.0)
                    .px(LG)
                    .items_center()
                    .justify_between(),
            )
            .children(|ui| {
                ui.text(title).text_size(TITLE_MD).font_semibold();

                ui.row().items_center().gap(MD).children(|ui| {
                    if let Some((is_err, ref msg)) = state.status {
                        let color = if is_err { t.error } else { t.on_surface_muted };
                        ui.text(msg)
                            .text_size(LABEL_SM)
                            .text_color(color)
                            .tabular_nums(true);
                    } else {
                        ui.text(ready_label).text_size(LABEL_SM).muted();
                    }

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

            ui.separator();

            // From row
            ui.container(
                Style::row()
                    .w_fill()
                    .h(40.0)
                    .px(LG)
                    .items_center()
                    .gap(MD),
            )
            .children(|ui| {
                ui.text(from_label).text_size(LABEL_SM).muted().w(56.0);
                ui.container(
                    Style::row()
                        .bg(t.surface_sidebar)
                        .border(1.0, t.outline)
                        .rounded(RADIUS_SM)
                        .px(SM)
                        .py(XS)
                        .gap(6.0)
                        .items_center(),
                )
                .children(|ui| {
                    ui.container(
                        Style::row()
                            .size(7.0, 7.0)
                            .rounded(RADIUS_FULL)
                            .bg(t.primary),
                    );
                    ui.text(account_email).text_size(MONO_SM).mono();
                });
            });

            ui.separator();

            // To row + Cc/Bcc toggles
            ui.container(
                Style::row()
                    .w_fill()
                    .h(40.0)
                    .px(LG)
                    .items_center()
                    .justify_between()
                    .gap(MD),
            )
            .children(|ui| {
                ui.row().w_fill().items_center().gap(MD).children(|ui| {
                    ui.text(to_label).text_size(LABEL_SM).muted().w(56.0);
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

            ui.separator();

            if state.show_cc || !state.cc_addrs.trim().is_empty() {
                ui.container(
                    Style::row()
                        .w_fill()
                        .h(38.0)
                        .px(LG)
                        .items_center()
                        .gap(MD),
                )
                .children(|ui| {
                    ui.text("Cc").text_size(LABEL_SM).muted().w(56.0);
                    ui.text_input(&mut state.cc_addrs)
                        .unframed()
                        .w_fill()
                        .placeholder(to_placeholder);
                });
                ui.separator();
            }

            if state.show_bcc || !state.bcc_addrs.trim().is_empty() {
                ui.container(
                    Style::row()
                        .w_fill()
                        .h(38.0)
                        .px(LG)
                        .items_center()
                        .gap(MD),
                )
                .children(|ui| {
                    ui.text("Bcc").text_size(LABEL_SM).muted().w(56.0);
                    ui.text_input(&mut state.bcc_addrs)
                        .unframed()
                        .w_fill()
                        .placeholder(to_placeholder);
                });
                ui.separator();
            }

            // Subject row
            ui.container(
                Style::row()
                    .w_fill()
                    .h(40.0)
                    .px(LG)
                    .items_center()
                    .gap(MD),
            )
            .children(|ui| {
                ui.text(subj_label).text_size(LABEL_SM).muted().w(56.0);
                ui.text_input(&mut state.subject)
                    .unframed()
                    .w_fill()
                    .placeholder(subj_placeholder);
            });

            ui.separator();

            // Body editor area (fills remaining vertical space)
            let extra_rows_h = if state.show_cc || !state.cc_addrs.trim().is_empty() {
                39.0
            } else {
                0.0
            } + if state.show_bcc || !state.bcc_addrs.trim().is_empty() {
                39.0
            } else {
                0.0
            };
            let att_strip_h = if state.attachments.is_empty() {
                44.0
            } else {
                68.0
            };
            let body_h = (modal_h - 45.0 - 123.0 - extra_rows_h - att_strip_h - 49.0).max(120.0);

            ui.container(
                Style::column()
                    .w_fill()
                    .h(body_h)
                    .bg(t.surface)
                    .px(LG)
                    .py(MD),
            )
            .children(|ui| {
                ui.textarea(&mut state.body)
                    .unframed()
                    .multiline(10)
                    .max_rows(14)
                    .w_fill()
                    .placeholder(body_placeholder);
            });

            ui.separator();

            // Attachments strip
            ui.container(
                Style::row()
                    .w_fill()
                    .min_h(44.0)
                    .bg(t.surface_sidebar)
                    .px(LG)
                    .py(SM)
                    .items_center()
                    .justify_between()
                    .gap(SM)
                    .flex_wrap(),
            )
            .children(|ui| {
                ui.row().items_center().gap(SM).flex_wrap().children(|ui| {
                    for (idx, att) in state.attachments.iter().enumerate() {
                        let size_str = format_attachment_size(att.bytes.len());
                        ui.container(
                            Style::row()
                                .bg(t.surface)
                                .border(1.0, t.outline)
                                .rounded(RADIUS_DEFAULT)
                                .px(SM)
                                .py(XS)
                                .gap(6.0)
                                .items_center(),
                        )
                        .children(|ui| {
                            ui.icon(IconName::Paperclip)
                                .size(13)
                                .text_color(t.on_surface_muted);
                            ui.text(&att.filename).text_size(LABEL_SM).font_medium();
                            ui.text(format!("· {size_str}"))
                                .text_size(MONO_SM)
                                .mono()
                                .muted()
                                .tabular_nums(true);
                            if ui
                                .button("")
                                .icon(IconName::Close)
                                .icon_only()
                                .tooltip(remove_att_tip)
                                .ghost()
                                .small()
                                .clicked()
                            {
                                remove_att_idx = Some(idx);
                            }
                        });
                    }
                });

                if ui
                    .button(attach_label)
                    .icon(IconName::Paperclip)
                    .outline()
                    .small()
                    .clicked()
                {
                    action = ComposeModalAction::PickFiles;
                }
            });

            ui.separator();

            // Footer bar (48px)
            ui.container(
                Style::row()
                    .w_fill()
                    .h(48.0)
                    .bg(t.surface)
                    .rounded_b(RADIUS_MD - 1.0)
                    .px(LG)
                    .items_center()
                    .justify_between(),
            )
            .children(|ui| {
                ui.row().items_center().gap(SM).children(|ui| {
                    if ui
                        .button(send_label)
                        .icon(IconName::Send)
                        .primary()
                        .loading(is_sending)
                        .clicked()
                        && !is_sending
                    {
                        action = ComposeModalAction::Send;
                    }

                    if ui.button(save_draft_label).outline().clicked() {
                        action = ComposeModalAction::SaveDraft;
                    }
                });

                if ui
                    .button(discard_label)
                    .icon(IconName::Trash)
                    .ghost()
                    .clicked()
                {
                    action = ComposeModalAction::Discard;
                }
            });
        });
    });

    if let Some(idx) = remove_att_idx {
        if idx < state.attachments.len() {
            state.attachments.remove(idx);
        }
    }

    let _ = LABEL_MD;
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
