#![allow(dead_code)]

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lang {
    En,
    Vi,
}

#[inline]
pub(crate) fn tr(lang: Lang, en: &'static str, vi: &'static str) -> &'static str {
    match lang {
        Lang::En => en,
        Lang::Vi => vi,
    }
}

pub(crate) fn contacts_title(lang: Lang) -> &'static str {
    tr(lang, "Contacts", "Sổ liên lạc")
}

pub(crate) fn contacts_close_tip(lang: Lang) -> &'static str {
    tr(lang, "Close contacts", "Đóng sổ liên lạc")
}

pub(crate) fn contacts_search_placeholder(lang: Lang) -> &'static str {
    tr(lang, "Search contacts...", "Tìm liên hệ...")
}

pub(crate) fn contacts_all_pill(lang: Lang) -> &'static str {
    tr(lang, "All", "Tất cả")
}

pub(crate) fn contacts_favorites_pill(lang: Lang) -> &'static str {
    tr(lang, "Favorites", "Yêu thích")
}

pub(crate) fn contacts_new_btn(lang: Lang) -> &'static str {
    tr(lang, "New Contact", "Thêm liên hệ")
}

pub(crate) fn contacts_import_btn(lang: Lang) -> &'static str {
    tr(lang, "Import from Mail", "Nhập từ thư")
}

pub(crate) fn contacts_import_tip(lang: Lang) -> &'static str {
    tr(
        lang,
        "Harvest contacts from existing sent and received emails",
        "Thu thập liên hệ từ thư đã gửi và đã nhận",
    )
}

pub(crate) fn contacts_empty_list(lang: Lang) -> &'static str {
    tr(
        lang,
        "No contacts yet. Click + New Contact or Import from Mail.",
        "Chưa có liên hệ. Nhấn + Thêm liên hệ hoặc Nhập từ thư.",
    )
}

pub(crate) fn contacts_editor_new_title(lang: Lang) -> &'static str {
    tr(lang, "New Contact", "Liên hệ mới")
}

pub(crate) fn contacts_editor_edit_title(lang: Lang) -> &'static str {
    tr(lang, "Contact Details", "Chi tiết liên hệ")
}

pub(crate) fn contacts_name_label(lang: Lang) -> &'static str {
    tr(lang, "Name", "Họ tên")
}

pub(crate) fn contacts_name_placeholder(lang: Lang) -> &'static str {
    tr(lang, "Nguyen Van A", "Nguyễn Văn A")
}

pub(crate) fn contacts_email_label(lang: Lang) -> &'static str {
    tr(lang, "Email", "Email")
}

pub(crate) fn contacts_email_placeholder(lang: Lang) -> &'static str {
    tr(lang, "name@company.com", "ten@congty.com")
}

pub(crate) fn contacts_company_label(lang: Lang) -> &'static str {
    tr(lang, "Company", "Công ty")
}

pub(crate) fn contacts_company_placeholder(lang: Lang) -> &'static str {
    tr(lang, "Organization or team...", "Công ty hoặc phòng ban...")
}

pub(crate) fn contacts_notes_label(lang: Lang) -> &'static str {
    tr(lang, "Notes", "Ghi chú")
}

pub(crate) fn contacts_notes_placeholder(lang: Lang) -> &'static str {
    tr(lang, "Optional notes...", "Ghi chú thêm...")
}

pub(crate) fn contacts_favorite_toggle(lang: Lang) -> &'static str {
    tr(lang, "Mark as favorite contact", "Đánh dấu liên hệ yêu thích")
}

pub(crate) fn contacts_save_btn(lang: Lang) -> &'static str {
    tr(lang, "Save Contact", "Lưu liên hệ")
}

pub(crate) fn contacts_delete_btn(lang: Lang) -> &'static str {
    tr(lang, "Delete", "Xóa")
}

pub(crate) fn contacts_compose_btn(lang: Lang) -> &'static str {
    tr(lang, "Compose Email", "Soạn thư")
}

pub(crate) fn contacts_compose_tip(lang: Lang) -> &'static str {
    tr(
        lang,
        "Open Compose window addressed to this contact",
        "Mở cửa sổ soạn thư gửi cho liên hệ này",
    )
}

pub(crate) fn contacts_email_required_err(lang: Lang) -> &'static str {
    tr(
        lang,
        "Please enter a valid email address.",
        "Vui lòng nhập địa chỉ email hợp lệ.",
    )
}

pub(crate) fn contacts_saved_msg(lang: Lang, label: &str) -> String {
    match lang {
        Lang::En => format!("Saved contact '{label}'."),
        Lang::Vi => format!("Đã lưu liên hệ '{label}'."),
    }
}

pub(crate) fn contacts_harvested_msg(lang: Lang, count: usize) -> String {
    match lang {
        Lang::En => format!("Imported {count} contacts from mail history."),
        Lang::Vi => format!("Đã nhập {count} liên hệ từ lịch sử thư."),
    }
}

pub(crate) fn contacts_uses_pill(lang: Lang, count: u32) -> String {
    match lang {
        Lang::En => format!("{count}×"),
        Lang::Vi => format!("{count}×"),
    }
}

pub(crate) fn compose_title(lang: Lang) -> &'static str {
    tr(lang, "New Message", "Soạn thư mới")
}

pub(crate) fn compose_close_tip(lang: Lang) -> &'static str {
    tr(
        lang,
        "Close compose dialog (Esc)",
        "Đóng hộp thoại soạn thư (Esc)",
    )
}

pub(crate) fn compose_from_prefix(lang: Lang) -> &'static str {
    tr(lang, "From:", "Từ:")
}

pub(crate) fn compose_to_label(lang: Lang) -> &'static str {
    tr(lang, "To", "Đến")
}

pub(crate) fn compose_subject_label(lang: Lang) -> &'static str {
    tr(lang, "Subject", "Tiêu đề")
}

pub(crate) fn compose_to_placeholder(lang: Lang) -> &'static str {
    tr(
        lang,
        "Type name or email, comma-separated...",
        "Nhập tên hoặc email, cách nhau bởi dấu phẩy...",
    )
}

pub(crate) fn compose_subject_placeholder(lang: Lang) -> &'static str {
    tr(lang, "Add a subject...", "Nhập tiêu đề...")
}

pub(crate) fn compose_body_placeholder(lang: Lang) -> &'static str {
    tr(lang, "Write your message...", "Nhập nội dung thư...")
}

pub(crate) fn compose_contacts_btn(lang: Lang) -> &'static str {
    tr(lang, "Contacts", "Danh bạ")
}

pub(crate) fn compose_contacts_tip(lang: Lang) -> &'static str {
    tr(
        lang,
        "Pick recipients from your Contacts (Esc → p)",
        "Chọn người nhận từ sổ liên lạc (Esc → p)",
    )
}

pub(crate) fn compose_picker_placeholder(lang: Lang) -> &'static str {
    tr(lang, "Filter contacts...", "Lọc liên hệ...")
}

pub(crate) fn compose_picker_empty(lang: Lang) -> &'static str {
    tr(lang, "No matching contacts", "Không tìm thấy liên hệ")
}

pub(crate) fn compose_attach_btn(lang: Lang) -> &'static str {
    tr(lang, "Attach Files", "Đính kèm tệp")
}

pub(crate) fn compose_remove_att_tip(lang: Lang) -> &'static str {
    tr(lang, "Remove attachment", "Gỡ tệp đính kèm")
}

pub(crate) fn compose_remove_chip_tip(lang: Lang) -> &'static str {
    tr(lang, "Remove recipient", "Gỡ người nhận")
}

pub(crate) fn compose_signature_prefix(lang: Lang) -> &'static str {
    tr(lang, "Signature:", "Chữ ký:")
}

pub(crate) fn compose_signature_none(lang: Lang) -> &'static str {
    tr(lang, "None", "Không có")
}

pub(crate) fn compose_signature_tip(lang: Lang) -> &'static str {
    tr(
        lang,
        "Select or cycle signature (Esc → g)",
        "Chọn hoặc đổi nhanh chữ ký (Esc → g)",
    )
}

pub(crate) fn compose_send_btn(lang: Lang, is_sending: bool) -> &'static str {
    match (is_sending, lang) {
        (true, Lang::En) => "Sending...",
        (true, Lang::Vi) => "Đang gửi...",
        (false, Lang::En) => "Send",
        (false, Lang::Vi) => "Gửi",
    }
}

pub(crate) fn compose_save_draft_btn(lang: Lang) -> &'static str {
    tr(lang, "Save Draft", "Lưu nháp")
}

pub(crate) fn compose_draft_saved_badge(lang: Lang) -> &'static str {
    tr(lang, "Saved", "Đã lưu")
}

pub(crate) fn compose_discard_btn(lang: Lang) -> &'static str {
    tr(lang, "Discard", "Hủy bỏ")
}

pub(crate) fn compose_ready_label(lang: Lang) -> &'static str {
    tr(
        lang,
        "Esc: Normal · Esc Esc: Close",
        "Esc: Normal · Esc 2x: Đóng",
    )
}

pub(crate) fn compose_shortcuts_btn(lang: Lang) -> &'static str {
    tr(lang, "Shortcuts", "Phím tắt")
}

pub(crate) fn compose_shortcuts_tip(lang: Lang) -> &'static str {
    tr(
        lang,
        "Keyboard shortcuts (? in Normal / F1)",
        "Bảng phím tắt (? ở Normal / F1)",
    )
}

pub(crate) fn compose_shortcuts_title(lang: Lang) -> &'static str {
    tr(lang, "Compose Vim Shortcuts (INSERT ↔ NORMAL)", "Phím tắt Vim soạn thư (INSERT ↔ NORMAL)")
}

pub(crate) fn compose_cc_tip(lang: Lang) -> &'static str {
    tr(lang, "Toggle Cc field (Esc → c)", "Hiện/ẩn trường Cc (Esc → c)")
}

pub(crate) fn compose_bcc_tip(lang: Lang) -> &'static str {
    tr(lang, "Toggle Bcc field (Esc → b)", "Hiện/ẩn trường Bcc (Esc → b)")
}

pub(crate) fn compose_attach_tip(lang: Lang) -> &'static str {
    tr(lang, "Attach files (Esc → a)", "Đính kèm tệp (Esc → a)")
}

pub(crate) fn compose_save_draft_tip(lang: Lang) -> &'static str {
    tr(lang, "Save draft (Esc → w / Ctrl+S)", "Lưu nháp (Esc → w / Ctrl+S)")
}

pub(crate) fn compose_discard_tip(lang: Lang) -> &'static str {
    tr(lang, "Discard draft (Esc → dd)", "Hủy thư nháp (Esc → dd)")
}

pub(crate) fn compose_vim_mode_tip(lang: Lang) -> &'static str {
    tr(
        lang,
        "Click or press Esc to toggle INSERT ↔ NORMAL mode",
        "Nhấn hoặc bấm Esc để chuyển chế độ INSERT ↔ NORMAL",
    )
}

pub(crate) fn compose_shortcut_rows(lang: Lang) -> &'static [(&'static str, &'static str)] {
    match lang {
        Lang::En => &[
            ("Esc", "Normal mode / Close (2nd Esc)"),
            ("t / c / b / s / i", "Jump to To / Cc / Bcc / Subject / Body"),
            ("j / k + Enter", "Move between fields & edit"),
            ("p", "Contacts picker (search + ↑/↓ + Enter)"),
            ("a", "Attach files"),
            ("g", "Cycle signature"),
            ("w", "Save draft (Ctrl+S in Insert)"),
            ("dd", "Discard draft"),
            ("Ctrl+Enter", "Send email"),
            ("? / q", "Shortcuts help · Close modal"),
        ],
        Lang::Vi => &[
            ("Esc", "Chế độ Normal / Đóng (Esc lần 2)"),
            ("t / c / b / s / i", "Nhảy tới Đến / Cc / Bcc / Tiêu đề / Nội dung"),
            ("j / k + Enter", "Di chuyển giữa các trường & sửa"),
            ("p", "Mở Danh bạ (lọc + ↑/↓ + Enter)"),
            ("a", "Đính kèm tệp"),
            ("g", "Đổi nhanh chữ ký"),
            ("w", "Lưu nháp (Ctrl+S ở Insert)"),
            ("dd", "Hủy thư nháp"),
            ("Ctrl+Enter", "Gửi thư"),
            ("? / q", "Bảng phím tắt · Đóng cửa sổ"),
        ],
    }
}

pub(crate) fn settings_signatures_tab(lang: Lang) -> &'static str {
    tr(lang, "Signatures", "Chữ ký")
}

pub(crate) fn signatures_header_subtitle(lang: Lang) -> &'static str {
    tr(
        lang,
        "Create reusable email signatures and choose when they insert automatically",
        "Tạo chữ ký email dùng lại và chọn thời điểm tự động chèn",
    )
}

pub(crate) fn signatures_new_btn(lang: Lang) -> &'static str {
    tr(lang, "New Signature", "Tạo chữ ký")
}

pub(crate) fn signatures_empty_list(lang: Lang) -> &'static str {
    tr(
        lang,
        "No signatures yet. Click + New Signature to create one.",
        "Chưa có chữ ký. Nhấn + Tạo chữ ký để thêm mới.",
    )
}

pub(crate) fn signatures_default_badge(lang: Lang) -> &'static str {
    tr(lang, "Default", "Mặc định")
}

pub(crate) fn signatures_new_badge(lang: Lang) -> &'static str {
    tr(lang, "New", "Thư mới")
}

pub(crate) fn signatures_reply_badge(lang: Lang) -> &'static str {
    tr(lang, "Reply", "Trả lời")
}

pub(crate) fn signatures_name_label(lang: Lang) -> &'static str {
    tr(lang, "Signature Name", "Tên chữ ký")
}

pub(crate) fn signatures_name_placeholder(lang: Lang) -> &'static str {
    tr(lang, "Work / Personal...", "Công việc / Cá nhân...")
}

pub(crate) fn signatures_set_default(lang: Lang) -> &'static str {
    tr(lang, "Set as default signature", "Đặt làm chữ ký mặc định")
}

pub(crate) fn signatures_include_new(lang: Lang) -> &'static str {
    tr(lang, "Auto-insert on new emails", "Tự động chèn khi soạn thư mới")
}

pub(crate) fn signatures_include_reply(lang: Lang) -> &'static str {
    tr(
        lang,
        "Auto-insert on replies & forwards",
        "Tự động chèn khi trả lời & chuyển tiếp",
    )
}

pub(crate) fn signatures_body_label(lang: Lang) -> &'static str {
    tr(lang, "Signature Body", "Nội dung chữ ký")
}

pub(crate) fn signatures_body_placeholder(lang: Lang) -> &'static str {
    tr(
        lang,
        "Best regards,\nYour Name\nTitle · Company",
        "Trân trọng,\nHọ và tên\nChức danh · Công ty",
    )
}

pub(crate) fn signatures_preview_label(lang: Lang) -> &'static str {
    tr(lang, "Live Preview", "Xem trước")
}

pub(crate) fn signatures_save_btn(lang: Lang) -> &'static str {
    tr(lang, "Save Signature", "Lưu chữ ký")
}

pub(crate) fn signatures_delete_btn(lang: Lang) -> &'static str {
    tr(lang, "Delete", "Xóa")
}

pub(crate) fn signatures_name_required_err(lang: Lang) -> &'static str {
    tr(
        lang,
        "Signature name cannot be empty.",
        "Tên chữ ký không được để trống.",
    )
}

pub(crate) fn signatures_saved_msg(lang: Lang, name: &str) -> String {
    match lang {
        Lang::En => format!("Saved signature '{name}'."),
        Lang::Vi => format!("Đã lưu chữ ký '{name}'."),
    }
}

pub(crate) fn signatures_layout_label(lang: Lang) -> &'static str {
    tr(lang, "Layout", "Bố cục")
}

pub(crate) fn signatures_layout_single(lang: Lang) -> &'static str {
    tr(lang, "1 Column", "1 cột")
}

pub(crate) fn signatures_layout_two(lang: Lang) -> &'static str {
    tr(lang, "2 Columns", "2 cột")
}

pub(crate) fn signatures_image_label(lang: Lang) -> &'static str {
    tr(lang, "Logo / Image", "Ảnh / Logo")
}

pub(crate) fn signatures_choose_image(lang: Lang) -> &'static str {
    tr(lang, "Choose Image...", "Chọn ảnh...")
}

pub(crate) fn signatures_remove_image(lang: Lang) -> &'static str {
    tr(lang, "Remove Image", "Gỡ ảnh")
}

pub(crate) fn signatures_image_pos_label(lang: Lang) -> &'static str {
    tr(lang, "Position", "Vị trí")
}

pub(crate) fn signatures_pos_left(lang: Lang) -> &'static str {
    tr(lang, "Left", "Trái")
}

pub(crate) fn signatures_pos_top(lang: Lang) -> &'static str {
    tr(lang, "Top", "Trên")
}

pub(crate) fn signatures_pos_right(lang: Lang) -> &'static str {
    tr(lang, "Right", "Phải")
}

pub(crate) fn signatures_image_width_label(lang: Lang) -> &'static str {
    tr(lang, "Width", "Rộng")
}

pub(crate) fn signatures_show_divider(lang: Lang) -> &'static str {
    tr(lang, "Show vertical divider", "Hiện đường kẻ dọc")
}

pub(crate) fn signatures_left_col_label(lang: Lang) -> &'static str {
    tr(lang, "Left Column", "Cột trái")
}

pub(crate) fn signatures_left_col_placeholder(lang: Lang) -> &'static str {
    tr(lang, "Optional tagline or role under logo", "Chức danh hoặc khẩu hiệu dưới logo")
}

pub(crate) fn signatures_right_col_label(lang: Lang) -> &'static str {
    tr(lang, "Right Column", "Cột phải")
}

pub(crate) fn signatures_right_col_placeholder(lang: Lang) -> &'static str {
    tr(
        lang,
        "Full Name\nTitle · Department\nPhone · Email · Website",
        "Họ và tên\nChức danh · Phòng ban\nĐiện thoại · Email · Website",
    )
}

pub(crate) fn signatures_rich_badge(lang: Lang) -> &'static str {
    tr(lang, "Rich signature", "Chữ ký định dạng")
}

pub(crate) fn signatures_detach_tooltip(lang: Lang) -> &'static str {
    tr(lang, "Remove signature from this email", "Gỡ chữ ký khỏi thư này")
}

pub(crate) fn rules_criteria_heading(lang: Lang) -> &'static str {
    tr(lang, "Matches messages with...", "Khớp thư có...")
}

pub(crate) fn rules_from_label(lang: Lang) -> &'static str {
    tr(lang, "From", "Từ (From)")
}

pub(crate) fn rules_from_placeholder(lang: Lang) -> &'static str {
    tr(
        lang,
        "alice@company.com, @domain.com (comma or newline)",
        "alice@company.com, @domain.com (cách nhau bởi dấu phẩy hoặc xuống dòng)",
    )
}

pub(crate) fn rules_to_label(lang: Lang) -> &'static str {
    tr(lang, "To / Cc", "Đến / Cc")
}

pub(crate) fn rules_to_placeholder(lang: Lang) -> &'static str {
    tr(
        lang,
        "team@company.com, @lists.org",
        "team@company.com, @lists.org",
    )
}

pub(crate) fn rules_subject_label(lang: Lang) -> &'static str {
    tr(lang, "Subject", "Tiêu đề")
}

pub(crate) fn rules_subject_placeholder(lang: Lang) -> &'static str {
    tr(lang, "Invoice, Weekly Report", "Hóa đơn, Báo cáo tuần")
}

pub(crate) fn rules_has_words_label(lang: Lang) -> &'static str {
    tr(lang, "Has the words", "Có các từ")
}

pub(crate) fn rules_has_words_placeholder(lang: Lang) -> &'static str {
    tr(lang, "urgent, contract, renewal", "khẩn cấp, hợp đồng, gia hạn")
}

pub(crate) fn rules_doesnt_have_label(lang: Lang) -> &'static str {
    tr(lang, "Doesn't have", "Không chứa")
}

pub(crate) fn rules_doesnt_have_placeholder(lang: Lang) -> &'static str {
    tr(lang, "newsletter, unsubscribe", "quảng cáo, hủy đăng ký")
}

pub(crate) fn rules_has_attachment_label(lang: Lang) -> &'static str {
    tr(lang, "Has attachment", "Có tệp đính kèm")
}

pub(crate) fn rules_larger_than_kb(lang: Lang) -> &'static str {
    tr(lang, "Larger than (KB)", "Lớn hơn (KB)")
}

pub(crate) fn rules_smaller_than_kb(lang: Lang) -> &'static str {
    tr(lang, "Smaller than (KB)", "Nhỏ hơn (KB)")
}

pub(crate) fn rules_match_all_label(lang: Lang) -> &'static str {
    tr(lang, "Match ALL (Gmail default)", "Khớp TẤT CẢ (mặc định)")
}

pub(crate) fn rules_match_any_label(lang: Lang) -> &'static str {
    tr(lang, "Match ANY", "Khớp BẤT KỲ")
}

pub(crate) fn rules_actions_heading(lang: Lang) -> &'static str {
    tr(lang, "When a message matches...", "Khi thư khớp điều kiện...")
}

pub(crate) fn rules_skip_inbox_label(lang: Lang) -> &'static str {
    tr(lang, "Skip the Inbox (Archive it)", "Bỏ qua Hộp thư đến (Lưu trữ)")
}

pub(crate) fn rules_mark_read_label(lang: Lang) -> &'static str {
    tr(lang, "Mark as read", "Đánh dấu đã đọc")
}

pub(crate) fn rules_star_label(lang: Lang) -> &'static str {
    tr(lang, "Star it", "Gắn dấu sao")
}

pub(crate) fn rules_move_to_trash_label(lang: Lang) -> &'static str {
    tr(
        lang,
        "Delete it (Move to local Trash — POP3 DELE is never sent)",
        "Xóa (Chuyển vào Thùng rác cục bộ — không bao giờ gửi POP3 DELE)",
    )
}

pub(crate) fn rules_stop_processing_label(lang: Lang) -> &'static str {
    tr(lang, "Stop processing more rules", "Dừng xử lý các quy tắc sau")
}

pub(crate) fn rules_preview_btn(lang: Lang) -> &'static str {
    tr(lang, "Preview Matches", "Xem trước thư khớp")
}

pub(crate) fn rules_preview_count(lang: Lang, count: usize) -> String {
    match lang {
        Lang::En => {
            if count == 0 {
                "No matching emails found".to_string()
            } else if count == 1 {
                "Matches 1 existing email".to_string()
            } else {
                format!("Matches {count} existing emails")
            }
        }
        Lang::Vi => {
            if count == 0 {
                "Không tìm thấy thư nào khớp".to_string()
            } else {
                format!("Khớp {count} thư hiện có")
            }
        }
    }
}

pub(crate) fn rules_apply_on_save_label(lang: Lang, preview_count: Option<usize>) -> String {
    match (lang, preview_count) {
        (Lang::En, Some(n)) if n > 0 => format!("Apply to matching emails ({n})"),
        (Lang::En, _) => "Apply to matching emails".to_string(),
        (Lang::Vi, Some(n)) if n > 0 => format!("Áp dụng cho thư khớp ({n})"),
        (Lang::Vi, _) => "Áp dụng cho thư khớp".to_string(),
    }
}
