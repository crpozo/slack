//! The posts of an account that is followed: its picture (a reel's cover), what it says, when,
//! whose it is and the way to it on Instagram, where a reel plays. The web's `NewsSocial.tsx`.

use std::collections::HashSet;

use gpui::{
    Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, div, px, rgb, rgba,
};
use slack_core::apps::news::{Account, AccountStatus, Post, compact, post_date, short_caption};

use super::News;
use super::paper::{card, grid, kicker, meta, opens, three, title};
use super::picture::cover;
use crate::theme::{self, color, tint};
use crate::ui::images::Images;
use crate::ui::kit;
use crate::ui::message::copyable;

/// `failed`: what is followed couldn't be known at all. `open`: the texts shown whole.
pub fn page(
    account: &Account,
    posts: &[&Post],
    failed: bool,
    open: &HashSet<String>,
    width: f32,
    images: &Entity<Images>,
    cx: &Context<News>,
) -> Div {
    let handle = format!("@{}", account.username);
    let about = match account.followers.filter(|it| *it > 0) {
        Some(followers) => format!("{handle} · {} seguidores", compact(followers)),
        None => format!("{handle} en Instagram"),
    };
    let page = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(28.))
        .child(title(account.display_name.clone(), &about));
    if posts.is_empty() {
        return page.child(empty(account, failed));
    }
    let old = (account.status == AccountStatus::Error).then(|| {
        notice().child(
            "No pudimos leer Instagram hace un momento: estas son las últimas publicaciones que \
             teníamos.",
        )
    });
    let posts = posts
        .iter()
        .enumerate()
        .map(|(ix, it)| post(ix, it, &handle, open.contains(&it.id), images, cx));
    page.children(old)
        .child(grid(three(width), 16.).children(posts))
}

/// Something that isn't as it should be, and isn't an error.
pub fn notice() -> Div {
    div()
        .w_full()
        .px_4()
        .py(px(10.))
        .border_l_2()
        .border_color(color(theme::WARNING))
        .bg(tint(theme::WARNING, 0.1))
}

fn empty(account: &Account, failed: bool) -> Div {
    let name = &account.username;
    let text: String = match account.status {
        _ if failed => {
            "No pudimos cargar las publicaciones ahora. Vuelve a intentarlo en un momento.".into()
        }
        AccountStatus::Error => format!(
            "Por ahora no podemos leer las publicaciones de @{name}. Lo seguimos intentando; \
             mientras, puedes verlas en Instagram."
        ),
        AccountStatus::Ok | AccountStatus::Pending => format!(
            "Aún no hay publicaciones de @{name}. Las leemos cada 20 minutos: vuelve en un rato."
        ),
    };
    card()
        .flex()
        .flex_col()
        .items_start()
        .gap_3()
        .child(kit::muted(text).line_height(px(22.)))
        .child(
            kit::link("account", format!("Abrir @{name} en Instagram"))
                .font_weight(FontWeight::SEMIBOLD)
                .underline()
                .on_click(opens(&format!("https://www.instagram.com/{name}/"))),
        )
}

fn post(
    ix: usize,
    post: &Post,
    handle: &str,
    open: bool,
    images: &Entity<Images>,
    cx: &Context<News>,
) -> Div {
    let (kind, without) = match (post.is_video, post.is_album) {
        (true, _) => ("Reel", "Reel"),
        (false, true) => ("Álbum", "Imagen"),
        (false, false) => ("Publicación", "Imagen"),
    };
    let badge = post.is_video.then(|| {
        div()
            .absolute()
            .left(px(8.))
            .bottom(px(8.))
            .px(px(10.))
            .py_1()
            .rounded_full()
            .bg(rgba(0x000000b3))
            .text_color(rgb(0xffffff))
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .child("▶ Ver en Instagram")
    });
    let behind = meta(&format!("{without} · {handle}")).into_any_element();
    let picture = cover(images, post.image_url.as_deref(), Some(behind), 12., cx)
        .aspect_square()
        .children(badge)
        .id(("post", ix))
        .cursor_pointer()
        .on_click(opens(&post.permalink));
    let short = short_caption(&post.caption);
    let caption = (!post.caption.is_empty()).then(|| {
        let shown = match &short {
            Some(short) if !open => short.clone(),
            _ => post.caption.clone(),
        };
        div()
            .line_height(px(22.))
            .child(copyable(("caption", ix), shown))
    });
    let fold = short.map(|_| {
        let id = post.id.clone();
        let says = if open { "ver menos" } else { "ver más" };
        kit::link(("fold", ix), says)
            .self_start()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color(theme::MUTED))
            .underline()
            .on_click(cx.listener(move |this, _, _, cx| this.unfold(&id, cx)))
    });
    card()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_3()
        .child(picture)
        .child(
            div()
                .flex()
                .gap(px(6.))
                .child(kicker(kind))
                .child(meta(&format!("· {}", post_date(&post.published_at)))),
        )
        .children(caption)
        .children(fold)
        // At the bottom of the card, however long the others of its row are.
        .child(div().flex_1())
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_between()
                .gap_x_3()
                .text_size(px(13.))
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(kit::muted("Crédito:"))
                        .child(kit::strong(handle.to_owned())),
                )
                .child(
                    kit::link(("see", ix), "Ver en Instagram")
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(theme::TEXT))
                        .underline()
                        .on_click(opens(&post.permalink)),
                ),
        )
}
