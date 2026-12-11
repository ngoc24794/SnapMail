#![allow(dead_code)]

use cpui::{IconName, Key, Scrollbar, Style, Ui};
use snapmail_core::{new_id, Contact};

use crate::i18n::{self, Lang};
use crate::theme::{
    Theme, BODY_SM, LABEL_MD, LABEL_SM, LG, MD, RADIUS_FULL, RADIUS_LG, RADIUS_MD, RADIUS_SM,
    RADIUS_XL, SM, TITLE_MD, TITLE_SM, XL, XS,
};

const CONTROL_H: f32 = 34.0;

#[derive(Debug, Clone, Default)]
pub struct ContactsModalState {
    pub is_open: bool,
    pub search_query: String,
    pub favorites_only: bool,
    pub selected_id: Option<String>,
    pub editing_id: Option<String>,
    pub name: String,
    pub email: String,
    pub company: String,
    pub notes: String,
    pub is_favorite: bool,
    pub status_banner: Option<(String, bool)>,
    has_initialized_selection: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContactsModalAction {
    None,
    SaveContact(Contact),
    DeleteContact(String),
    HarvestContacts,
    ComposeTo(String),
    Close,
}

impl ContactsModalState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open(&mut self) {
        self.is_open = true;
        self.status_banner = None;
    }

    pub fn close(&mut self) {
        self.is_open = false;
    }

    pub fn new_contact(&mut self) {
        self.selected_id = None;
        self.editing_id = None;
        self.name.clear();
        self.email.clear();
        self.company.clear();
        self.notes.clear();
        self.is_favorite = false;
        self.status_banner = None;
    }

    pub fn select_contact(&mut self, contact: &Contact) {
        self.selected_id = Some(contact.id.clone());
        self.editing_id = Some(contact.id.clone());
        self.name = contact.name.clone();
        self.email = contact.email.clone();
        self.company = contact.company.clone();
        self.notes = contact.notes.clone();
        self.is_favorite = contact.is_favorite;
    }

    pub fn on_contacts_loaded(&mut self, contacts: &[Contact]) {
        if let Some(editing_id) = self.editing_id.clone() {
            if let Some(updated) = contacts.iter().find(|c| c.id == editing_id) {
                self.select_contact(updated);
                return;
            }
        }
        if !self.has_initialized_selection {
            self.has_initialized_selection = true;
            if self.editing_id.is_none()
                && self.name.trim().is_empty()
                && self.email.trim().is_empty()
            {
                if let Some(first) = contacts.first() {
                    self.select_contact(first);
                }
            }
        }
    }

    pub fn on_contact_saved(&mut self, contact: &Contact, lang: Lang) {
        self.select_contact(contact);
        let label = if contact.name.trim().is_empty() {
            contact.email.as_str()
        } else {
            contact.name.as_str()
        };
        self.status_banner = Some((i18n::contacts_saved_msg(lang, label), false));
    }

    pub fn on_contacts_harvested(&mut self, count: usize, lang: Lang) {
        self.status_banner = Some((i18n::contacts_harvested_msg(lang, count), false));
    }

    pub fn on_error(&mut self, msg: &str) {
        self.status_banner = Some((msg.to_string(), true));
    }
}

pub fn format_compose_recipient(name: &str, email: &str) -> String {
    let clean_email = email.trim();
    let clean_name = name.trim();
    if clean_name.is_empty() {
        clean_email.to_string()
    } else {
        format!("{clean_name} <{clean_email}>")
    }
}

fn contact_initials(name: &str, email: &str) -> String {
    let source = if !name.trim().is_empty() {
        name.trim()
    } else {
        email.trim()
    };
    let mut parts = source
        .split(|c: char| c.is_whitespace() || c == '@' || c == '.')
        .filter(|s| !s.is_empty());
    let first = parts
        .next()
        .and_then(|s| s.chars().next())
        .unwrap_or('?')
        .to_ascii_uppercase();
    let second = parts
        .next()
        .and_then(|s| s.chars().next())
        .map(|c| c.to_ascii_uppercase());
    match second {
        Some(c) => format!("{first}{c}"),
        None => first.to_string(),
    }
}

fn filter_contacts<'a>(contacts: &'a [Contact], state: &ContactsModalState) -> Vec<&'a Contact> {
    let query = state.search_query.trim().to_lowercase();
    contacts
        .iter()
        .filter(|c| !state.favorites_only || c.is_favorite)
        .filter(|c| {
            if query.is_empty() {
                return true;
            }
            c.name.to_lowercase().contains(&query)
                || c.email.to_lowercase().contains(&query)
                || c.company.to_lowercase().contains(&query)
        })
        .collect()
}

pub fn render_contacts_modal(
    ui: &mut Ui<'_>,
    t: Theme,
    lang: Lang,
    contacts: &[Contact],
    state: &mut ContactsModalState,
) -> ContactsModalAction {
    if !state.is_open {
        return ContactsModalAction::None;
    }

    if ui.key_pressed(Key::Escape) {
        state.close();
        return ContactsModalAction::Close;
    }

    let mut action = ContactsModalAction::None;
    let (win_w, win_h) = ui.window_size();
    let modal_w = (win_w - 48.0).clamp(680.0, 900.0);
    let modal_h = (win_h - 48.0).clamp(480.0, 640.0);
    let filtered = filter_contacts(contacts, state);

    ui.container(
        Style::column()
            .absolute()
            .inset(0.0)
            .bg(t.scrim)
            .center()
            .p(XL),
    )
    .children(|ui| {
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
            ui.container(
                Style::column()
                    .w_fill()
                    .h_fill()
                    .rounded(RADIUS_XL - 1.0)
                    .overflow_hidden(),
            )
            .children(|ui| {
                // Header
                ui.container(
                    Style::row()
                        .w_fill()
                        .h(54.0)
                        .bg(t.modal_sidebar)
                        .rounded_t(RADIUS_XL - 1.0)
                        .px(LG)
                        .items_center()
                        .justify_between()
                        .gap(MD),
                )
                .children(|ui| {
                    ui.row().items_center().gap(SM).children(|ui| {
                        ui.container(
                            Style::row()
                                .size(26.0, 26.0)
                                .rounded(8.0)
                                .bg(t.primary_tint)
                                .items_center()
                                .justify_center(),
                        )
                        .children(|ui| {
                            ui.icon(IconName::Mail)
                                .size(14.0)
                                .text_color(t.on_primary_tint);
                        });

                        ui.text(i18n::contacts_title(lang))
                            .text_size(TITLE_MD)
                            .font_semibold()
                            .text_color(t.on_surface);

                        ui.container(
                            Style::row()
                                .bg(t.glass_pill)
                                .border(1.0, t.glass_border_subtle)
                                .rounded(RADIUS_FULL)
                                .px(SM)
                                .py(2.0)
                                .items_center(),
                        )
                        .children(|ui| {
                            ui.text(format!("{}", contacts.len()))
                                .text_size(11.0)
                                .font_semibold()
                                .text_color(t.on_surface_muted)
                                .tabular_nums(true);
                        });
                    });

                    ui.row().items_center().gap(SM).children(|ui| {
                        let ((), import_resp) = ui
                            .container(
                                Style::row()
                                    .h(CONTROL_H)
                                    .bg(t.glass_pill)
                                    .border(1.0, t.glass_border)
                                    .rounded(RADIUS_LG)
                                    .px(MD)
                                    .gap(6.0)
                                    .items_center(),
                            )
                            .children_with_response(|ui| {
                                ui.icon(IconName::Refresh)
                                    .size(13.0)
                                    .text_color(t.primary);
                                ui.text(i18n::contacts_import_btn(lang))
                                    .text_size(LABEL_SM)
                                    .font_medium()
                                    .text_color(t.on_surface);
                            });
                        if import_resp.clicked() {
                            action = ContactsModalAction::HarvestContacts;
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
                                .tooltip(i18n::contacts_close_tip(lang))
                                .ghost()
                                .small()
                                .clicked()
                            {
                                state.close();
                                action = ContactsModalAction::Close;
                            }
                        });
                    });
                });

                ui.container(Style::row().w_fill().h(1.0).bg(t.glass_border_subtle));

                // 2-pane body
                ui.row().w_fill().h_fill().children(|ui| {
                    // Left Pane: Search, filter pills, + New Contact, scrollable list
                    ui.container(
                        Style::column()
                            .w(320.0)
                            .h_fill()
                            .bg(t.modal_sidebar)
                            .p(MD)
                            .gap(SM),
                    )
                    .children(|ui| {
                        // Search box
                        ui.container(
                            Style::row()
                                .w_fill()
                                .h(CONTROL_H)
                                .bg(t.glass_pill)
                                .border(1.0, t.glass_border_subtle)
                                .rounded(RADIUS_LG)
                                .px(SM)
                                .gap(6.0)
                                .items_center(),
                        )
                        .children(|ui| {
                            ui.icon(IconName::Search)
                                .size(14.0)
                                .text_color(t.on_surface_muted);
                            ui.key("contacts_search", |ui| {
                                ui.text_input(&mut state.search_query)
                                    .unframed()
                                    .w_fill()
                                    .placeholder(i18n::contacts_search_placeholder(lang));
                            });
                        });

                        // Filter pills + New Contact button
                        ui.row()
                            .w_fill()
                            .items_center()
                            .justify_between()
                            .gap(XS)
                            .children(|ui| {
                                ui.row().items_center().gap(XS).children(|ui| {
                                    render_filter_pill(
                                        ui,
                                        t,
                                        i18n::contacts_all_pill(lang),
                                        !state.favorites_only,
                                        || state.favorites_only = false,
                                    );
                                    render_filter_pill(
                                        ui,
                                        t,
                                        i18n::contacts_favorites_pill(lang),
                                        state.favorites_only,
                                        || state.favorites_only = true,
                                    );
                                });

                                let ((), new_resp) = ui
                                    .container(
                                        Style::row()
                                            .h(28.0)
                                            .bg(t.primary_tint)
                                            .rounded(RADIUS_MD)
                                            .px(SM)
                                            .gap(4.0)
                                            .items_center(),
                                    )
                                    .children_with_response(|ui| {
                                        ui.icon(IconName::Plus)
                                            .size(12.0)
                                            .text_color(t.on_primary_tint);
                                        ui.text(i18n::contacts_new_btn(lang))
                                            .text_size(11.0)
                                            .font_semibold()
                                            .text_color(t.on_primary_tint);
                                    });
                                if new_resp.clicked() {
                                    state.new_contact();
                                }
                            });

                        // Scrollable contact list
                        ui.container(Style::column().w_fill().h_fill().overflow_hidden())
                            .children(|ui| {
                                ui.scroll()
                                    .scrollbar(Scrollbar::Auto)
                                    .w_fill()
                                    .h_fill()
                                    .children(|ui| {
                                        if filtered.is_empty() {
                                            ui.container(
                                                Style::column()
                                                    .w_fill()
                                                    .p(LG)
                                                    .items_center()
                                                    .justify_center(),
                                            )
                                            .children(|ui| {
                                                ui.text(i18n::contacts_empty_list(lang))
                                                    .text_size(BODY_SM)
                                                    .text_color(t.on_surface_muted);
                                            });
                                        } else {
                                            ui.column().w_fill().pr(12.0).gap(XS).children(|ui| {
                                                for contact in &filtered {
                                                    let selected = state.selected_id.as_deref()
                                                        == Some(contact.id.as_str());
                                                    let ((), row_resp) = ui
                                                        .container(
                                                            Style::row()
                                                                .w_fill()
                                                                .when(selected, |s| {
                                                                    s.bg(t.card_selected_bg)
                                                                        .border(
                                                                            1.0,
                                                                            t.card_selected_border,
                                                                        )
                                                                })
                                                                .rounded(RADIUS_LG)
                                                                .p(SM)
                                                                .gap(SM)
                                                                .items_center(),
                                                        )
                                                        .hover(|s| {
                                                            if selected {
                                                                s.bg(t.card_selected_bg)
                                                            } else {
                                                                s.bg(t.nav_hover_bg)
                                                            }
                                                        })
                                                        .children_with_response(|ui| {
                                                            // Avatar initials circle
                                                            ui.container(
                                                                Style::row()
                                                                    .size(34.0, 34.0)
                                                                    .rounded(RADIUS_FULL)
                                                                    .bg(t.primary_tint)
                                                                    .items_center()
                                                                    .justify_center(),
                                                            )
                                                            .children(|ui| {
                                                                ui.text(contact_initials(
                                                                    &contact.name,
                                                                    &contact.email,
                                                                ))
                                                                .text_size(12.0)
                                                                .font_semibold()
                                                                .text_color(t.on_primary_tint);
                                                            });

                                                            // Name, email, company
                                                            ui.column()
                                                                .w_fill()
                                                                .gap(2.0)
                                                                .children(|ui| {
                                                                    ui.row()
                                                                        .w_fill()
                                                                        .items_center()
                                                                        .justify_between()
                                                                        .gap(XS)
                                                                        .children(|ui| {
                                                                            let primary_label =
                                                                                if contact
                                                                                    .name
                                                                                    .trim()
                                                                                    .is_empty()
                                                                                {
                                                                                    contact
                                                                                        .email
                                                                                        .as_str()
                                                                                } else {
                                                                                    contact
                                                                                        .name
                                                                                        .as_str()
                                                                                };
                                                                            ui.text(primary_label)
                                                                                .text_size(LABEL_MD)
                                                                                .font_semibold()
                                                                                .text_color(
                                                                                    t.on_surface,
                                                                                )
                                                                                .truncate();

                                                                            ui.row()
                                                                                .items_center()
                                                                                .gap(4.0)
                                                                                .children(|ui| {
                                                                                    if contact
                                                                                        .is_favorite
                                                                                    {
                                                                                        ui.icon(IconName::Star)
                                                                                            .size(12.0)
                                                                                            .text_color(t.primary);
                                                                                    }
                                                                                    if contact
                                                                                        .use_count
                                                                                        > 0
                                                                                    {
                                                                                        ui.container(
                                                                                            Style::row()
                                                                                                .bg(t.glass_pill)
                                                                                                .border(1.0, t.glass_border_subtle)
                                                                                                .rounded(RADIUS_FULL)
                                                                                                .px(6.0)
                                                                                                .py(1.0),
                                                                                        )
                                                                                        .children(|ui| {
                                                                                            ui.text(i18n::contacts_uses_pill(lang, contact.use_count))
                                                                                                .text_size(10.0)
                                                                                                .mono()
                                                                                                .text_color(t.on_surface_muted)
                                                                                                .tabular_nums(true);
                                                                                        });
                                                                                    }
                                                                                });
                                                                        });

                                                                    ui.row()
                                                                        .w_fill()
                                                                        .items_center()
                                                                        .gap(6.0)
                                                                        .children(|ui| {
                                                                            ui.text(&contact.email)
                                                                                .text_size(11.0)
                                                                                .mono()
                                                                                .text_color(
                                                                                    t.on_surface_muted,
                                                                                )
                                                                                .truncate();

                                                                            if !contact
                                                                                .company
                                                                                .trim()
                                                                                .is_empty()
                                                                            {
                                                                                ui.container(
                                                                                    Style::row()
                                                                                        .bg(t.glass_pill)
                                                                                        .border(1.0, t.glass_border_subtle)
                                                                                        .rounded(RADIUS_SM)
                                                                                        .px(5.0)
                                                                                        .py(1.0),
                                                                                )
                                                                                .children(|ui| {
                                                                                    ui.text(&contact.company)
                                                                                        .text_size(10.0)
                                                                                        .text_color(t.on_surface_muted)
                                                                                        .truncate();
                                                                                });
                                                                            }
                                                                        });
                                                                });
                                                        });
                                                    if row_resp.clicked() {
                                                        state.select_contact(contact);
                                                        state.status_banner = None;
                                                    }
                                                }
                                            });
                                        }
                                    });
                            });
                    });

                    ui.container(Style::column().w(1.0).h_fill().bg(t.glass_border_subtle));

                    // Right Pane: Contact detail/editor form
                    ui.container(
                        Style::column()
                            .w_fill()
                            .h_fill()
                            .p(LG)
                            .gap(MD)
                            .justify_between(),
                    )
                    .children(|ui| {
                        ui.column().w_fill().gap(MD).children(|ui| {
                            // Editor Title + Prominent Compose Email button
                            ui.row()
                                .w_fill()
                                .items_center()
                                .justify_between()
                                .gap(SM)
                                .children(|ui| {
                                    let editor_title = if state.editing_id.is_some() {
                                        i18n::contacts_editor_edit_title(lang)
                                    } else {
                                        i18n::contacts_editor_new_title(lang)
                                    };
                                    ui.text(editor_title)
                                        .text_size(TITLE_SM)
                                        .font_semibold()
                                        .text_color(t.on_surface);

                                    let valid_email = state.email.trim().contains('@');
                                    if state.editing_id.is_some() && valid_email {
                                        let ((), compose_resp) = ui
                                            .container(
                                                Style::row()
                                                    .h(CONTROL_H)
                                                    .bg(t.compose_btn_bg)
                                                    .rounded(RADIUS_LG)
                                                    .px(MD)
                                                    .gap(6.0)
                                                    .items_center(),
                                            )
                                            .children_with_response(|ui| {
                                                ui.icon(IconName::Send)
                                                    .size(13.0)
                                                    .text_color(t.on_primary);
                                                ui.text(i18n::contacts_compose_btn(lang))
                                                    .text_size(LABEL_SM)
                                                    .font_semibold()
                                                    .text_color(t.on_primary);
                                            });
                                        if compose_resp.clicked() {
                                            let recipient = format_compose_recipient(
                                                &state.name,
                                                &state.email,
                                            );
                                            action = ContactsModalAction::ComposeTo(recipient);
                                        }
                                    }
                                });

                            if let Some((ref msg, is_err)) = state.status_banner {
                                let (bg, border, fg) = if is_err {
                                    (t.danger_hover_bg, t.danger_text, t.danger_text)
                                } else {
                                    (t.primary_tint, t.primary, t.on_primary_tint)
                                };
                                ui.container(
                                    Style::row()
                                        .w_fill()
                                        .bg(bg)
                                        .border(1.0, border)
                                        .rounded(RADIUS_LG)
                                        .px(MD)
                                        .py(SM),
                                )
                                .children(|ui| {
                                    ui.text(msg).text_size(LABEL_SM).text_color(fg);
                                });
                            }

                            // Form card
                            ui.container(
                                Style::column()
                                    .w_fill()
                                    .bg(t.modal_card_bg)
                                    .border(1.0, t.glass_border_subtle)
                                    .rounded(RADIUS_LG)
                                    .p(MD)
                                    .gap(MD),
                            )
                            .children(|ui| {
                                render_form_field(
                                    ui,
                                    t,
                                    "contact_name",
                                    i18n::contacts_name_label(lang),
                                    &mut state.name,
                                    i18n::contacts_name_placeholder(lang),
                                );
                                render_form_field(
                                    ui,
                                    t,
                                    "contact_email",
                                    i18n::contacts_email_label(lang),
                                    &mut state.email,
                                    i18n::contacts_email_placeholder(lang),
                                );
                                render_form_field(
                                    ui,
                                    t,
                                    "contact_company",
                                    i18n::contacts_company_label(lang),
                                    &mut state.company,
                                    i18n::contacts_company_placeholder(lang),
                                );

                                ui.column().w_fill().gap(XS).children(|ui| {
                                    ui.text(i18n::contacts_notes_label(lang))
                                        .text_size(LABEL_SM)
                                        .font_medium()
                                        .text_color(t.on_surface_muted);
                                    ui.container(
                                        Style::column()
                                            .w_fill()
                                            .bg(t.glass_pill)
                                            .border(1.0, t.glass_border_subtle)
                                            .rounded(RADIUS_MD)
                                            .p(SM),
                                    )
                                    .children(|ui| {
                                        ui.key("contact_notes", |ui| {
                                            ui.textarea(&mut state.notes)
                                                .unframed()
                                                .multiline(4)
                                                .max_rows(6)
                                                .w_fill()
                                                .placeholder(i18n::contacts_notes_placeholder(lang));
                                        });
                                    });
                                });

                                ui.checkbox(
                                    &mut state.is_favorite,
                                    i18n::contacts_favorite_toggle(lang),
                                );
                            });
                        });

                        // Bottom action bar: Delete (left) + Save (right)
                        ui.row()
                            .w_fill()
                            .items_center()
                            .justify_between()
                            .gap(SM)
                            .children(|ui| {
                                if let Some(ref id) = state.editing_id {
                                    let delete_id = id.clone();
                                    let ((), del_resp) = ui
                                        .container(
                                            Style::row()
                                                .h(CONTROL_H)
                                                .rounded(RADIUS_LG)
                                                .px(MD)
                                                .gap(6.0)
                                                .items_center(),
                                        )
                                        .hover(|s| s.bg(t.danger_hover_bg))
                                        .children_with_response(|ui| {
                                            ui.icon(IconName::Trash)
                                                .size(13.0)
                                                .text_color(t.danger_text);
                                            ui.text(i18n::contacts_delete_btn(lang))
                                                .text_size(LABEL_SM)
                                                .font_medium()
                                                .text_color(t.danger_text);
                                        });
                                    if del_resp.clicked() {
                                        action = ContactsModalAction::DeleteContact(delete_id);
                                        state.new_contact();
                                    }
                                } else {
                                    ui.container(Style::row().w(1.0));
                                }

                                let ((), save_resp) = ui
                                    .container(
                                        Style::row()
                                            .h(CONTROL_H)
                                            .bg(t.primary)
                                            .rounded(RADIUS_LG)
                                            .px(LG)
                                            .gap(6.0)
                                            .items_center(),
                                    )
                                    .children_with_response(|ui| {
                                        ui.icon(IconName::Check)
                                            .size(13.0)
                                            .text_color(t.on_primary);
                                        ui.text(i18n::contacts_save_btn(lang))
                                            .text_size(LABEL_SM)
                                            .font_semibold()
                                            .text_color(t.on_primary);
                                    });
                                if save_resp.clicked() {
                                    let email = state.email.trim().to_string();
                                    if email.is_empty() || !email.contains('@') {
                                        state.status_banner = Some((
                                            i18n::contacts_email_required_err(lang).to_string(),
                                            true,
                                        ));
                                    } else {
                                        let existing = state
                                            .editing_id
                                            .as_ref()
                                            .and_then(|id| contacts.iter().find(|c| c.id == *id));
                                        let contact = Contact {
                                            id: state
                                                .editing_id
                                                .clone()
                                                .unwrap_or_else(new_id),
                                            name: state.name.trim().to_string(),
                                            email,
                                            company: state.company.trim().to_string(),
                                            notes: state.notes.trim().to_string(),
                                            is_favorite: state.is_favorite,
                                            use_count: existing.map(|c| c.use_count).unwrap_or(0),
                                            last_used_ts: existing
                                                .map(|c| c.last_used_ts)
                                                .unwrap_or(0),
                                            updated_at: 0,
                                        };
                                        state.editing_id = Some(contact.id.clone());
                                        state.selected_id = Some(contact.id.clone());
                                        action = ContactsModalAction::SaveContact(contact);
                                    }
                                }
                            });
                    });
                });
            });
        });
    });

    action
}

fn render_filter_pill(
    ui: &mut Ui<'_>,
    t: Theme,
    label: &str,
    active: bool,
    on_click: impl FnOnce(),
) {
    let ((), resp) = ui
        .container(
            Style::row()
                .h(28.0)
                .when(active, |s| {
                    s.bg(t.nav_active_bg)
                        .border(1.0, t.nav_active_border)
                })
                .rounded(RADIUS_FULL)
                .px(SM)
                .items_center(),
        )
        .hover(|s| {
            if active {
                s.bg(t.nav_active_bg)
            } else {
                s.bg(t.nav_hover_bg)
            }
        })
        .children_with_response(|ui| {
            ui.text(label)
                .text_size(11.0)
                .font_medium()
                .text_color(if active {
                    t.on_surface
                } else {
                    t.on_surface_muted
                });
        });
    if resp.clicked() {
        on_click();
    }
}

fn render_form_field(
    ui: &mut Ui<'_>,
    t: Theme,
    key: &str,
    label: &str,
    value: &mut String,
    placeholder: &str,
) {
    ui.column().w_fill().gap(XS).children(|ui| {
        ui.text(label)
            .text_size(LABEL_SM)
            .font_medium()
            .text_color(t.on_surface_muted);
        ui.container(
            Style::row()
                .w_fill()
                .h(CONTROL_H)
                .bg(t.glass_pill)
                .border(1.0, t.glass_border_subtle)
                .rounded(RADIUS_MD)
                .px(SM)
                .items_center(),
        )
        .children(|ui| {
            ui.key(key, |ui| {
                ui.text_input(value)
                    .unframed()
                    .w_fill()
                    .placeholder(placeholder);
            });
        });
    });
}
