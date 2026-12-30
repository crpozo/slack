//! The emoji picker.

use std::collections::HashSet;
use std::ops::Range;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Render, ScrollStrategy,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    UniformListScrollHandle, Window, actions, div, px, uniform_list,
};
use gpui_base::Scrollbar;
use gpui_base::input::{Input, InputEvent, InputState};

use crate::settings::Settings;
use crate::theme::{self, color, tint};

actions!(emoji, [Close]);

/// One click away next to a message: the web's first ones, to the letter. With or without
/// its variation selector, an emoji would be two reactions.
pub const QUICK: [&str; 3] = ["👍\u{fe0f}", "❤\u{fe0f}", "😂"];

/// Light to dark: what makes an emoji of that tone, after its first character.
const TONES: [char; 5] = [
    '\u{1f3fb}',
    '\u{1f3fc}',
    '\u{1f3fd}',
    '\u{1f3fe}',
    '\u{1f3ff}',
];
const HAND: &str = "👋";

const COLUMNS: usize = 9;
const CELL: f32 = 36.;

/// After `gpui_base::init`: of two bindings for the box, the last one wins.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", Close, Some("EmojiPicker > Input")),
        KeyBinding::new("escape", Close, Some("EmojiPicker")),
    ]);
}

pub enum EmojiEvent {
    Pick(String),
    Close,
}

enum Row {
    Title(&'static str),
    Emoji(Vec<SharedString>),
}

/// A panel of its own size: whoever opens it says where it goes.
pub struct EmojiPicker {
    input: Entity<InputState>,
    recent: Vec<String>,
    tone: u8,
    /// The tones are there to choose from.
    toning: bool,
    rows: Vec<Row>,
    scroll: UniformListScrollHandle,
    _typed: Subscription,
}

impl EventEmitter<EmojiEvent> for EmojiPicker {}

impl EmojiPicker {
    /// `recent`: the last ones this person used, the latest first.
    pub fn new(recent: Vec<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search emoji"));
        input.update(cx, |input, cx| input.focus(window, cx));
        let _typed = cx.subscribe(&input, |this, input, event, cx| match event {
            InputEvent::Change => {
                this.rows = rows(&input.read(cx).value(), &this.recent, this.tone);
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            }
            InputEvent::PressEnter { .. } if !input.read(cx).value().trim().is_empty() => {
                let first = this.rows.iter().find_map(|row| match row {
                    Row::Emoji(emoji) => emoji.first(),
                    Row::Title(_) => None,
                });
                if let Some(emoji) = first {
                    cx.emit(EmojiEvent::Pick(emoji.to_string()));
                }
            }
            _ => {}
        });
        let tone = cx.global::<Settings>().skin_tone;
        Self {
            input,
            rows: rows("", &recent, tone),
            tone,
            toning: false,
            recent,
            scroll: UniformListScrollHandle::new(),
            _typed,
        }
    }

    fn set_tone(&mut self, tone: u8, cx: &mut Context<Self>) {
        Settings::change(cx, |settings| settings.skin_tone = tone);
        self.tone = tone;
        self.toning = false;
        self.rows = rows(&self.input.read(cx).value(), &self.recent, tone);
        cx.notify();
    }

    fn tones(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        const NAMES: [&str; 6] = [
            "Default",
            "Light",
            "Medium-light",
            "Medium",
            "Medium-dark",
            "Dark",
        ];
        div()
            .flex_none()
            .mx_2()
            .mb_1()
            .flex()
            .items_center()
            .gap_1()
            .children((0..=5u8).map(|tone| {
                let swatch = div()
                    .id(("tone", usize::from(tone)))
                    .size(px(30.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .cursor_pointer()
                    .text_size(px(18.))
                    .hover(|s| s.bg(color(theme::HOVER)))
                    .tooltip(super::tip(NAMES[usize::from(tone)].into()))
                    .child(toned(HAND, tone))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_tone(tone, cx)));
                match tone == self.tone {
                    true => swatch.bg(tint(theme::PRIMARY, 0.25)),
                    false => swatch,
                }
            }))
    }

    fn draw(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        range
            .filter_map(|ix| Some((ix, self.rows.get(ix)?)))
            .map(|(ix, row)| match row {
                Row::Title(title) => div()
                    .h(px(CELL))
                    .px_2()
                    .pb_1()
                    .flex()
                    .items_end()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(theme::MUTED))
                    .child(*title)
                    .into_any_element(),
                Row::Emoji(emoji) => div()
                    .h(px(CELL))
                    .flex()
                    .children(emoji.iter().enumerate().map(|(column, emoji)| {
                        let picked = emoji.clone();
                        div()
                            .id(ix * COLUMNS + column)
                            .size(px(CELL))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .cursor_pointer()
                            .text_size(px(21.))
                            .hover(|s| s.bg(color(theme::HOVER)))
                            .child(emoji.clone())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(EmojiEvent::Pick(picked.to_string()));
                            }))
                    }))
                    .into_any_element(),
            })
            .collect()
    }
}

impl Render for EmojiPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let nothing = self.rows.is_empty();
        div()
            .id("emoji-picker")
            .occlude()
            .w(px(CELL * COLUMNS as f32 + 28.))
            .h(px(400.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .bg(color(theme::RAISED))
            .shadow_lg()
            .key_context("EmojiPicker")
            .on_action(cx.listener(|_, _: &Close, _, cx| cx.emit(EmojiEvent::Close)))
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(EmojiEvent::Close)))
            .child(
                div()
                    .flex_none()
                    .m_2()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .border_1()
                            .border_color(color(theme::BORDER))
                            .bg(color(theme::BACKGROUND))
                            .child(Input::new(&self.input)),
                    )
                    .child(
                        div()
                            .id("skin-tone")
                            .flex_none()
                            .size(px(34.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .cursor_pointer()
                            .text_size(px(18.))
                            .hover(|s| s.bg(color(theme::HOVER)))
                            .tooltip(super::tip("Skin tone".into()))
                            .child(toned(HAND, self.tone))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toning = !this.toning;
                                cx.notify();
                            })),
                    ),
            )
            .children(self.toning.then(|| self.tones(cx)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .pl_2()
                    .children((!nothing).then(|| {
                        uniform_list("emoji", self.rows.len(), cx.processor(Self::draw))
                            .track_scroll(&self.scroll)
                            .size_full()
                    }))
                    .children((!nothing).then(|| Scrollbar::vertical(&self.scroll)))
                    .children(nothing.then(|| {
                        div()
                            .p_2()
                            .text_sm()
                            .text_color(color(theme::MUTED))
                            .child("No emoji found.")
                    })),
            )
    }
}

/// Lowercase and without accents, as the table is written.
fn fold(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' => 'a',
            'é' | 'è' => 'e',
            'í' | 'ì' => 'i',
            'ó' | 'ò' => 'o',
            'ú' | 'ù' | 'ü' => 'u',
            'ñ' => 'n',
            c => c,
        })
        .collect()
}

/// An emoji in a tone, to the letter of the web's; the same one, if it has no tones.
fn toned(emoji: &str, tone: u8) -> SharedString {
    let modifier = usize::from(tone)
        .checked_sub(1)
        .and_then(|at| TONES.get(at));
    let mut rest = emoji.chars();
    match (modifier, rest.next()) {
        (Some(modifier), Some(first)) if TONED.split_whitespace().any(|it| it == emoji) => {
            let rest = rest.as_str();
            let rest = rest.strip_prefix('\u{fe0f}').unwrap_or(rest);
            format!("{first}{modifier}{rest}").into()
        }
        _ => emoji.to_owned().into(),
    }
}

fn rows(query: &str, recent: &[String], tone: u8) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut section = |title: &'static str, emoji: Vec<SharedString>| {
        if !emoji.is_empty() {
            rows.push(Row::Title(title));
            rows.extend(emoji.chunks(COLUMNS).map(|row| Row::Emoji(row.to_vec())));
        }
    };
    let query = fold(query);
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        let recent = recent.iter().map(|emoji| emoji.clone().into()).collect();
        section("Recently used", recent);
        for group in groups() {
            let emoji = group.1.map(|(emoji, _)| toned(emoji, tone));
            section(group.0, emoji.collect());
        }
    } else {
        // The first section repeats some of the others.
        let mut seen = HashSet::new();
        let found = groups()
            .flat_map(|(_, emoji)| emoji)
            .filter(|(emoji, names)| {
                words.iter().all(|word| names.contains(word)) && seen.insert(*emoji)
            })
            .map(|(emoji, _)| toned(emoji, tone));
        section("Search results", found.collect());
    }
    rows
}

type Named = (&'static str, &'static str);

/// Each section's title, and its emoji with their names.
fn groups() -> impl Iterator<Item = (&'static str, impl Iterator<Item = Named>)> {
    // (The # key is an emoji too, but no space follows its #.)
    TABLE.split("# ").skip(1).map(|group| {
        let (title, emoji) = group.split_once('\n').unwrap_or((group, ""));
        (title, emoji.lines().filter_map(|line| line.split_once(' ')))
    })
}

/// Those of the table with a variant for each tone, and only one per tone.
const TONED: &str = "\
👋 🤚 🖐️ ✋️ 🖖 👌 🤌 🤏 ✌️ 🤞 🫰 🤟 🤘 🤙 👈️ 👉️ 👆️ 👇️ ☝️ 👍️ 👎️ \
✊️ 👊 🤛 🤜 👏 🙌 🫶 👐 🤲 🙏 ✍️ 💅 🤳 💪 👂️ 👃 👶 🧒 👦 👧 🧑 👨 👩 \
🧓 👴 👵 🙅 🙆 💁 🙋 🙇 🤦 🤷 🧑‍🎓 🧑‍🏫 🧑‍🍳 🧑‍💻 🧑‍🎨 🧑‍🚀 👮 \
🕵️ 👷 🎅 🦸 🚶 🏃 💃 🕺 🏊️ 🏋️ 🚴 🧘 🛌";

/// From emojibase (MIT), like the web's: its exact strings, and their names and tags in
/// English and Spanish.
const TABLE: &str = "\
# Getting Work Done
✅️ check mark button boton marca verificacion seleccion checked checkmark
👀 eyes ojos body googly look looking omg peep see seeing
🙌 raising hands manos levantadas celebrando celebracion celebration gesto
🙏 folded hands manos oracion gracias appreciate ask beg orar blessed favor
➕️ plus mas signo suma
👏 clapping hands manos aplaudiendo aplaudir applause approval palmas awesome
💡 light bulb bombilla comic electricidad idea luz
🎯 bullseye diana blanco dart juego direct entertainment game hit target
👋 waving hand mano saludando agitar bye cya saludar g2g saludo greetings gtg
👍️ thumbs up pulgar hacia arriba +1 mano good hand senal like yes
🎉 party popper canon confeti celebracion awesome birthday fiesta celebrate
1️⃣ keycap tecla uno one
2️⃣ keycap tecla dos two
3️⃣ keycap tecla tres three
📣 megaphone megafono comunicacion cheering sound
⚪️ white circle circulo blanco geometria geometric
🔵 blue circle circulo azul geometria geometric
🔴 red circle circulo rojo geometria geometric
🚀 rocket cohete espacio launch vehiculo rockets space travel
🔥 fire fuego llama af burn flame hot lit litaf tool
⏳️ hourglass not done reloj arena tiempo cayendo temporizador flowing hours
📌 pushpin chincheta tachuela collage
🐛 bug bicho gusano animal insecto garden
✍️ writing hand mano escribiendo escribir lapiz write
🤝 handshake apreton manos acuerdo agreement deal meeting
☕️ hot beverage bebida caliente cafe caffeine chai coffee drink morning
🏠️ house casa vivienda building country heart home ranch settle simple
🏢 office building edificio oficinas construccion city cubical job
💻️ laptop ordenador portatil computer pc office personal
📅 calendar calendario fecha date
🧠 brain cerebro inteligente intelligent smart
🤖 robot monstruo monster
⚠️ warning advertencia cuidado caution senal
❓️ red question mark interrogacion roja pregunta punctuation puntuacion
💬 speech balloon bocadillo dialogo conversacion bubble comic message sms
📎 paperclip
# Smileys & People
😀 grinning sonriendo cheerful divertido cheery feliz sonrisa happy laugh
😃 grinning big eyes sonriendo ojos grandes awesome divertido risa happy
😄 grinning smiling eyes sonriendo ojos sonrientes abierta sonrisa happy
😁 beaming smiling eyes radiante ojos sonrientes risa sonrisa grin grinning
😆 grinning squinting sonriendo ojos cerrados abierta closed boca eyes risa
😅 grinning sweat sonriendo sudor frio cold dejected risa excited mouth
🤣 rolling floor laughing revolviendose risa crying carcajada ojos cerrados
😂 tears joy llorando risa crying felicidad lagrima feels funny haha happy
🙂 slightly smiling sonriendo ligeramente sonrisa happy smile
🙃 upside down al reves hehe smile
🫠 melting derritiendose calor disappear derretido dissolve derretirse
😉 winking guinando ojo guino flirt heartbreaker sexy slide tease winks
😊 smiling eyes feliz ojos sonrientes blush rubor sonrisa glad satisfied
😇 smiling halo sonriendo aureola angel angelic sonrisa angels blessed fairy
🥰 smiling hearts sonriendo corazones adorar amor adore crush enamorada
😍 smiling heart eyes sonriendo ojos corazon amor 143 bae sonrisa feels
🤩 star struck sonriendo estrellas excited eyes sonrisa grinning smile starry
😘 blowing kiss lanzando beso adorbs bae flirt heart ily love lover miss muah
😗 kissing besando beso 143 date dating flirt ily love smooch smooches xoxo
😚 kissing closed eyes besando ojos cerrados beso 143 bae blush date dating
😙 kissing smiling eyes besando ojos sonrientes beso 143 closed date sonrisa
🥲 smiling tear sonriente lagrima agradecido aliviado glad emocionado
😋 savoring food saboreando comida delicious delicioso eat hambre rico full
😛 tongue sacando lengua awesome cool nice party stuck out sweet
😜 winking tongue sacando lengua guinando ojo crazy guino epic eye funny joke
🤪 zany loco grande crazy ojo eye pequeno eyes goofy large small
😝 squinting tongue ojos cerrados lengua fuera closed eye eyes sabor gross
🤑 money mouth lengua dinero boca paid
🤗 smiling open hands manos abrazando abrazo sonrisa hug hugging
🤭 hand over mouth mano sobre boca ostras uy giggle vaya giggling oops
🫢 open eyes hand over mouth ojos abiertos boca tapada alucinar amazement
🫣 peeking eye tapada ojo espiando espiar captivated fascinado embarrass
🤫 shushing pidiendo silencio callado quiet shh
🤔 thinking pensativa chin duda consider pensando hmm ponder pondering
🫡 saluting saludando ejercito orden good saludo luck sol ma am si ok vale
🤐 zipper mouth boca cerrada cremallera keep quiet secret shut
🤨 raised eyebrow ceja alzada desconfiado disapproval esceptico disbelief
😐️ neutral awkward inexpresivo blank deadpan expressionless fine jealous meh
😑 expressionless expresion awkward inexpresiva dead inexpresivo inexpresion
😶 without mouth boca awkward callado blank expressionless silencio mouthless
🫥 dotted line linea puntos depresivo depressed deprimido disappear
😏 smirking sonriendo superioridad boss listillo dapper flirt homie kidding
😒 unamused desaprobacion insatisfaccion bored rechazo fine jealous jel jelly
🙄 rolling eyes ojos blanco eyeroll frustracion vueltos shade ugh whatever
😬 grimacing haciendo mueca awk awkward dentist grimace grinning smile
🤥 lying mentiroso liar nariz lie pinocho pinocchio
😌 relieved alivio aliviado calm peace relief zen
😔 pensive desanimada alicaido awful bored desanimado dejected pensativo died
😪 sleepy sueno crying dormir good night sad sleeping tired
🤤 drooling babeando baba
😴 sleeping durmiendo bed dormido bedtime sueno zzz good goodnight nap tired
😷 medical mask mascarilla cold enfermo dentist malo dermatologist mascara
🤒 thermometer termometro enfermo ill malo sick
🤕 head bandage cabeza vendada dolor herida hurt injury ouch
🤢 nauseated nauseas gross vomitar nasty sick
🤮 vomiting vomitando enfermo barf malo ew vomitar gross puke sick spew throw
🤧 sneezing estornudando estornudar fever estornudo flu panuelo gesundheit
🥵 hot calor dying roja fiebre feverish golpe heat sudor panting red faced
🥶 cold frio congelada blue congelado faced helado freezing frostbite icicles
🥴 woozy grogui atontado dizzy entonado drunk eyes intoxicado mareado
😵 crossed out eyes mareada mareo dead dizzy feels knocked sick tired
🤯 exploding head cabeza explotando blown explosion explode mind mindblown no
🤠 cowboy hat sombrero vaquero cowgirl vaquera
🥳 partying fiesta capirote bday celebracion birthday celebrate gorro
🥸 disguised disfrazada careta eyebrow disimulo gafas glasses incognito nariz
😎 smiling sunglasses sonriendo gafas sol awesome beach guay bright bro
🤓 nerd empollon brainy clever friki expert friqui geek gifted glasses
🧐 monocle monoculo aristocratico classy estirado fancy rich stuffy wealthy
😕 confused confusion befuddled confuso confusing dunno frown hm meh not sad
🫤 diagonal mouth boca decepcionado confused confusion esceptico inseguro
😟 worried preocupada anxious preocupacion butterflies preocupado nerves
🙁 slightly frowning ceno ligeramente fruncido sad
😮 open mouth boca abierta believe forgot omg shocked surprised sympathy
😯 hushed estupefacta alucinado epic estupefacto sorprendido omg stunned
😲 astonished asombrada alucinado asombrado cost pasmado no omg shocked
😳 flushed sonrojada amazed colorado awkward sonrojado crazy dazed dead
🥺 pleading suplicante implorar begging ojos adorables big piedad eyes favor
🥹 holding back tears aguantandose lagrimas emocionado admiration aww llorar
😦 frowning open mouth ceno fruncido boca abierta caught guard scared scary
😧 anguished angustiada angustiado forgot scared scary stressed surprise
😨 fearful asustada asustado afraid anxious miedo blame miedoso scared
😰 anxious sweat ansiedad sudor blue frio cold eek mouth nervous open rushed
😥 sad but relieved triste pero aliviada aliviado anxious call decepcionado
😢 crying llorando awful llorar lagrima triste feels miss sad tear unhappy
😭 loudly crying llorando fuerte bawling llorar lagrima triste sad sob tear
😱 screaming fear gritando miedo asustado epic panico fearful munch scared
😖 confounded frustracion annoyed frustrado confused cringe distraught feels
😣 persevering desesperada concentrate desesperacion concentration
😞 disappointed decepcionada awful decepcionado blame dejected fail losing
😓 downcast sweat sudor frio close cold feels headache nervous sad scared
😩 weary agotada agotado crying cansado fail feels hungry mad nooo sleepy
😫 tired cansada cansado cost feels nap sneeze
🥱 yawning bostezo aburrido bedtime bored cansado dormido goodnight sueno nap
😤 steam from nose resoplando cabreo anger angry enfado feels fume fuming
😡 enraged cabreada cabreo anger angry enfadado furia feels mad maddening
😠 angry enfadada anger enfadado histerico blame feels frustrated mad
🤬 symbols mouth simbolos boca maldecir censor palabrota cursing cussing mad
😈 smiling horns sonriendo cuernos demon devil demonio sonrisa fairy
👿 angry horns enfadada cuernos demon demonio devil diablo fairy fairytale
💀 skull calavera body cuento dead monstruo death muerte fairy fairytale lmao
💩 pile poo caca ojos bs comic mierda doo mojon dung fml monster poop smelly
🤡 clown payaso
👻 ghost fantasma boo criatura creature cuento excited monstruo fairy
👽️ alien alienigena creature extraterrestrial criatura extraterrestre fairy
😺 grinning cat gato sonriendo animal feliz alegre sonrisa mouth open smile
😹 cat tears joy gato llorando risa animal lagrima laugh laughing lol
🙈 see no evil monkey mono ojos tapados embarrassed mal prohibido forbidden
🙉 hear no evil monkey mono oidos tapados animal ears prohibido forbidden
🙊 speak no evil monkey mono boca tapada animal prohibido forbidden gesture
💌 love letter carta amor heart corazon correo mail romance valentine
💘 heart arrow corazon flecha amor 143 adorbs emocion cupid date emotion ily
💝 heart ribbon corazon lazo 143 emocion anniversary emotion san valentin ily
💖 sparkling heart corazon brillante amor 143 emotion emocion excited good
💔 broken heart corazon roto break emocion partido crushed emotion
❤️ red heart corazon rojo emotion emocion love
🧡 orange heart corazon naranja 143 emocion
💛 yellow heart corazon amarillo 143 cardiac emocion emotion ily love
💚 green heart corazon verde 143 emocion emotion ily love romantic
💙 blue heart corazon azul 143 emocion emotion ily love romance
🩵 light blue heart corazon azul claro 143 celeste cian cute cyan emotion ily
💜 purple heart corazon morado 143 emocion bestest emotion ily love
🤎 brown heart corazon marron 143 emocion
🖤 black heart corazon negro evil wicked
🩶 grey heart corazon gris 143 emotion pizarra gray plata ily love silver
🤍 white heart corazon blanco 143 emocion
💯 hundred points cien puntos 100 pleno a+ agree clearly definitely faithful
💢 anger symbol simbolo enfado comic enfadado angry mad upset
💥 collision colision comic bomb boom collide explode
💫 dizzy simbolo mareo comic emocion shining estrella shooting star stars
💦 sweat droplets gotas sudor comic emocion drip drops splashing squirt water
💨 dashing away salir corriendo carrera correr cloud comic humo fart fast go
💭 thought balloon bocadillo pensamiento burbuja bubble comic cartoon cloud
💤 zzz simbolo sueno comic dormir good goodnight sleep sleeping sleepy tired
🤚 raised back hand dorso mano levantado backhand
🖐️ hand fingers splayed mano abierta dedo raised stop
✋️ raised hand mano levantada choca esos cinco five high stop
🖖 vulcan salute saludo vulcano mano finger hand spock hands
👌 ok hand senal aprobacion mano awesome bet dope fleek fosho got gotcha
🤌 pinched fingers dedos juntos apuntando hacia arriba gesto gesture italia
🤏 pinching hand mano pellizcando pellizco amount poco bit poquito fingers
✌️ victory hand mano senal victoria peace
🤞 crossed fingers dedos cruzados cruzar mano suerte hand luck
🫰 hand index finger thumb crossed mano dedo indice pulgar cruzados amor caro
🤟 love you gesture gesto te quiero mano fingers hand ily three
🤘 sign horns mano haciendo signo cuernos finger dedo hand rock
🤙 call me hand mano haciendo gesto llamar menique hang pulgar loose shaka
👈️ backhand index pointing left dorso mano indice izquierda dedo finger
👉️ backhand index pointing right dorso mano indice derecha dedo finger
👆️ backhand index pointing up dorso mano indice hacia arriba apuntar finger
👇️ backhand index pointing down dorso mano indice hacia abajo apuntar dedo
☝️ index pointing up dedo indice hacia arriba apuntar finger hand mano this
👎️ thumbs down pulgar hacia abajo mano bad dislike senal good hand nope
✊️ raised fist puno alto cerrado clenched mano punetazo hand punch
👊 oncoming fist puno cerrado punetazo absolutely agree boom bro bruh bump
🤛 left facing fist puno hacia izquierda leftwards
🤜 right facing fist puno hacia derecha rightwards
🫶 heart hands manos formando corazon amor love you
👐 open hands manos abiertas hug jazz swerve
🤲 palms up together palmas hacia arriba juntas oracion cupped dua hands pray
💅 nail polish pintarse unas cosmetica bored esmalte care manicura cosmetics
🤳 selfie autofoto camera camara phone telefono
💪 flexed biceps flexionado arm comic beast bench fuerte musculo bodybuilder
👂️ ear oreja cuerpo body ears hear hearing listen listening sound
👃 nose nariz cuerpo body noses nosey odor smell smells
👁️ eye ojo cuerpo body one
👄 mouth boca labios beauty body kiss kissing lips lipstick
👶 baby bebe joven babies nino children goo infant newborn pregnant young
🧒 child infante crio bright eyed genero grandchild joven kid neutro young
👦 boy nino joven bright eyed child grandson kid young younger
👧 girl nina chica bright eyed joven child daughter granddaughter kid virgo
🧑 person persona adulta genero neutro
👨 man hombre adulto bro
👩 woman mujer adulta lady
🧓 older person persona mayor adulto genero neutro elderly no especificado
👴 old man anciano hombre adult mayor bald elderly gramps grandfather grandpa
👵 old woman anciana mayor adult mujer elderly grandma grandmother granny
🙋 person raising hand persona mano levantada feliz gesture gesto levantar
🙅 person gesturing no persona haciendo gesto forbidden mano gesture hand
🙆 person gesturing ok persona haciendo gesto acuerdo exercise mano gesture
🤷 person shrugging persona encogida hombros duda doubt encogerse dunno guess
🤦 person facepalming persona mano frente again bewilder incredulidad
🙇 person bowing persona haciendo reverencia disculpa apology gesto ask
💁 person tipping hand persona mostrador informacion fetch mano flick flip
👮 police officer agente policia apprehend personas arrest citation cop law
🕵️ detective sleuth espia spy
👷 construction worker profesional construccion casco build obrero fix
🧑‍💻 technologist profesional tecnologia desarrollador coder informatico
🧑‍🏫 teacher docente educador instructor ensenanza lecturer professor maestro
🧑‍🎓 student estudiante graduado graduate licenciado universitario
🧑‍🍳 cook chef cocinero cocinillas guisandero pinche
🧑‍🎨 artist artista paleta palette pintor pinturas
🧑‍🚀 astronaut astronauta cohete rocket espacio space
🎅 santa claus papa noel celebracion celebration christmas cuento fantasia
🦸 superhero personaje superheroe bien good heroina superpower superheroina
🧘 person lotus position persona posicion loto meditacion cross yoga legged
🏃 person running persona corriendo carrera fast deporte hurry maraton
🚶 person walking persona caminando andar amble gait caminar hike man pace
💃 woman dancing mujer bailando bailar dance dancer elegant festive flair
🕺 man dancing hombre bailando bailar dance dancer elegant festive flair
🛌 person bed persona cama dormir hotel bedtime good goodnight nap sleep
👪️ family familia child
👣 footprints huellas pies barefoot clothing omw walk
# Animals & nature
🐵 monkey mono animal banana
🐶 dog perro adorbs mascota animal pet puppies puppy
🐺 wolf lobo animal
🦊 fox zorro animal
🐱 cat gato animal mascota kitten kitty pet
🦁 lion leon alpha animal zodiaco mane order rawr roar safari strong
🐯 tiger tigre animal big cat predator
🐴 horse caballo animal dressage equine farm horses
🦄 unicorn unicornio
🐮 cow vaca animal farm milk moo
🐷 pig cerdo animal bacon gorrino farm pork
🐸 frog rana animal
🐭 mouse raton animal
🐹 hamster animal mascota pet
🐰 rabbit conejo animal bunny mascota pet
🐻 bear oso animal grizzly growl honey
🐼 panda animal oso bamboo
🐨 koala animal marsupial australia bear down under
🐔 chicken gallina ave animal gallinacea bird pollo ornithology
🐧 penguin pinguino ave animal antarctica bird ornithology
🐦️ bird pajaro ave animal pajarillo ornithology
🦅 eagle aguila ave animal bird ornithology
🦉 owl buho ave animal lechuza bird pajaro ornithology wise
🐢 turtle tortuga galapago animal terrapin tortoise
🐍 snake serpiente culebra animal reptil bearer vibora ophiuchus serpent
🐙 octopus pulpo cefalopodo animal octopodo creature ocean
🦀 crab cangrejo animal cancer zodiac zodiaco
🐳 spouting whale ballena soltando chorro animal agua beach ocean
🐬 dolphin delfin cetaceo animal beach flipper ocean
🐟️ fish pez pececillo animal pescado dinner piscis fishes zodiaco fishing
🦋 butterfly mariposa bonito insect insecto pretty
🐝 honeybee abeja insecto animal miel bumblebee nature spring
🐞 lady beetle mariquita cochinilla animal insecto garden ladybird ladybug
🐌 snail caracol caracola animal molusco escargot garden nature slug
🕷️ spider arana insecto animal
🌸 cherry blossom flor cerezo flower plant spring springtime
🌹 rose rosa flor beauty elegant flower love plant red valentine
🌻 sunflower girasol flor outdoors plant
🌷 tulip tulipan flor blossom flower growth plant
🌱 seedling planta joven planton sapling sprout young
🌳 deciduous tree arbol hoja caduca caducifolio forest green habitat shedding
🌵 cactus planta desert drought nature
🌴 palm tree palmera arbol beach palma plant tropical
🍀 four leaf clover trebol cuatro hojas suerte irish lucky plant
🍁 maple leaf hoja arce falling
🍂 fallen leaf hojas caidas autumn falling
# Food & drink
🍎 red apple manzana roja fruta diet poma food fruit health ripe
🍌 banana platano fruit fruta potassium
🍇 grapes uvas agracejo dionysus fruta fruit racimo
🍓 strawberry fresa freson fruta fruit
🍉 watermelon sandia fruta fruit
🍊 tangerine mandarina fruta naranja citrus fruit nectarine orange vitamin
🍋 lemon limon citron citrus citrico fruit fruta sour
🍍 pineapple pina ananas colada fruta fruit tropical
🥑 avocado aguacate comida food fruta fruit
🍅 tomato tomate ensalada food fruta fruit verdura vegetable
🌽 ear corn espiga maiz mazorca crops mijo farm maize maze
🥕 carrot zanahoria comida food verdura vegetable
🌶️ hot pepper chile picante planta
🍞 bread pan molde carbs rebanada food tostada grain loaf restaurant toast
🧀 cheese wedge cuna queso trozo
🥚 egg huevo comida breakfast food
🍳 cooking cocinar freir breakfast huevo easy sarten egg fry frying over pan
🥓 bacon beicon breakfast carne food comida meat panceta
🍔 hamburger hamburguesa eat fast food hungry
🍟 french fries patatas fritas papas fast food restaurante
🍕 pizza porcion cheese restaurante food hungry pepperoni slice
🌭 hot dog perrito caliente salchicha frankfurter hotdog sausage
🌮 taco comida mexican mexicano
🌯 burrito comida mexican mexicano wrap tex
🥗 green salad ensalada bol food comida verde
🍝 spaghetti espagueti pasta food restaurante meatballs
🍜 steaming bowl tazon fideos calientes chinos chopsticks ramen food noodle
🍣 sushi restaurante food
🍦 soft ice cream cucurucho helado dulce dessert food restaurante icecream
🍩 doughnut donut berlina breakfast pastel dessert rosquilla food sweet
🍪 cookie galleta dulce chip pasta chocolate postre dessert sweet
🎂 birthday cake tarta cumpleanos celebracion bday celebration dessert happy
🍰 shortcake trozo tarta pedazo restaurante dessert pastry slice sweet
🍫 chocolate bar tableta barra candy restaurante dessert halloween sweet
🍿 popcorn palomitas maiz movie
🍺 beer mug jarra cerveza bar alcohol ale restaurante booze drink drinking
🍻 clinking beer mugs jarras cerveza brindando bar alcohol booze restaurante
🍷 wine glass copa vino bar alcohol bebida beverage vaso booze club drink
🍸️ cocktail glass copa coctel bar alcohol booze restaurante club drink
🥂 clinking glasses copas brindando bebida celebrate brindar brindis
🍾 bottle popping cork botella descorchada bar beber cava drink corcho
🧉 mate bebida drink infusion
🥤 cup straw vaso pajita refresco zumo drink juice malt soda soft water
🍽️ fork knife plate cuchillo tenedor plato cooking dinner restaurante eat
# Travel & places
🌍️ globe showing europe africa globo terraqueo mostrando europa earth mundo
🌎️ globe showing americas globo terraqueo mostrando earth mundo planeta
🗺️ world map mapa mundial mapamundi mundo
⛰️ mountain montana monte
🌋 volcano erupcion eruption volcanica mountain nature
🏖️ beach umbrella playa sombrilla
🏝️ desert island desierta
🏥 hospital doctor building edificio medicina medicine medico
🏦 bank banco banca building edificio
🏫 school colegio edificio building escuela
🏭️ factory fabrica edificio building industria
⛪️ church iglesia cristianismo bless cruz chapel edificio christian religion
🌃 night stars noche estrellada estrellas
🌅 sunrise amanecer salida sol morning nature
🌆 cityscape at dusk ciudad al atardecer building edificios paisaje evening
🚗 automobile coche automovil car vehiculo driving vehicle
🚕 taxi coche cab vehiculo cabbie car drive vehicle yellow
🚌 bus autobus school transporte vehicle
🚑️ ambulance ambulancia asistencia medica emergency transporte vehicle
🚒 fire engine coche bomberos camion fuego truck vehiculo
🚚 delivery truck camion reparto mercancias car transporte drive vehiculo
🚲️ bicycle bicicleta bike vehiculo class cycling cyclist gang ride spin
🛵 motor scooter escuter
🏍️ motorcycle carreras racing motocicleta vehiculo
🚂 locomotive locomotora vapor caboose tren engine vehiculo railway steam
✈️ airplane avion aeroplano aeroplane fly flying jet travel
🚁 helicopter helicoptero aspas rotores roflcopter vehiculo travel volar
🚢 ship barco vehiculo boat passenger travel
⛵️ sailboat velero barco vela resort yate sailing sea yacht
⚓️ anchor ancla barco ship gancho tool
🚦 vertical traffic light semaforo luz drove intersection senales trafico
🚧 construction obras construccion barrier senal
⌛️ hourglass done reloj arena tiempo temporizador sand time timer
⏰️ alarm clock reloj despertador alarma hours hrs late time waiting
⏱️ stopwatch cronometro reloj clock time
🕐️ one clock punto 00 reloj time
🌙 crescent moon luna creciente espacio ramadan space
☀️ sun sol espacio bright rayos rays soleado space sunny weather
⭐️ star estrella estelar astronomy medium stars white
🌟 glowing star estrella brillante glittery resplandeciente night shining
☁️ cloud nube tiempo weather
⛅️ sun behind cloud sol detras nube nubes cloudy weather
🌧️ cloud rain nube lluvia weather
⛈️ cloud lightning rain nube rayo lluvia trueno thunder thunderstorm
🌈 rainbow arcoiris colores gay lluvia genderqueer glbt glbtq lesbian lgbt
☔️ umbrella rain drops paraguas gotas lluvia clothing weather
⚡️ high voltage alto voltaje electricidad danger peligro electricity senal
❄️ snowflake copo nieve frio cold weather
⛄️ snowman without muneco nieve cold
🌊 water wave ola mar nature oceano surf surfer surfing
💧 droplet gota agua cold comic sudor nature sad sweat tear water weather
# Activities
🎈 balloon globo celebracion birthday celebrate celebration
🎊 confetti ball bola confeti celebracion celebrate celebration party woohoo
🎁 wrapped gift regalo celebracion birthday envoltorio bow presente box
🎄 christmas tree arbol navidad abeto celebration celebracion
🎃 jack lantern calabaza halloween celebration celebracion linterna pumpkin
✨️ sparkles chispas bengala magic estrellas star
🎆 fireworks fuegos artificiales celebracion boom celebration entertainment
🏆️ trophy trofeo premio champion champs prize slay sport victory win winning
🥇 1st place medal medalla oro first primero gold
🥈 2nd place medal medalla plata segundo second silver
🥉 3rd place medal medalla bronce bronze tercero third
🏅 sports medal medalla deportiva award premio gold winner
⚽️ soccer ball balon futbol football sport
🏀 basketball balon baloncesto canasta hoop deporte sport
🏈 american football balon futbol americano deporte bowl sport super
⚾️ baseball beisbol balon sport pelota
🎾 tennis pelota tenis deporte ball racquet sport
🏐 volleyball pelota voleibol balon juego game
🎳 bowling bolos bola ball game juego sport strike
🥊 boxing glove guante boxeo deporte
🏋️ person lifting weights persona levantando pesas halterofilia barbell
🏊️ person swimming persona nadando nadar freestyle natacion sport swimmer
🚴 person biking persona bicicleta bicycle ciclismo bicyclist ciclista bike
⛳️ flag hole banderin hoyo golf sport
🎣 fishing pole cana pescar entertainment entretenimiento esparcimiento pez
🎮️ video game mando videoconsola juego controller entertainment videojuego
🎲 game die dado juego dice entertainment
🧩 puzzle piece pieza puzle conectar clue interlocking pista jigsaw
♟️ chess pawn peon ajedrez dupe expendable
🎨 artist palette paleta pintor arte artista artsy pintura arty colorful
🎭️ performing arts mascaras teatro actuacion actor arte actress artes
# Objects
👓️ glasses gafas accesorios clothing ojo eye ropa eyeglasses eyewear
👕 shirt camiseta ropa blue casual clothes clothing collar dressed shopping
👗 dress vestido mujer clothes ropa clothing dressed fancy shopping
👟 running shoe zapatilla deportiva calzado athletic correr clothes ropa
🎒 backpack mochila escolar colegio backpacking bag bookbag education
👑 crown corona accesorios clothing complementos family reina king rey
💍 ring anillo diamante diamond engaged engagement married romance shiny
💎 gem stone piedra preciosa diamante diamond gema engagement joya jewel
🔊 speaker high volume altavoz volumen alto loud music sound
🔇 muted speaker altavoz silenciado marca cancelacion quiet silencio silent
🔔 bell campana break church sound
🔕 bell slash campana signo cancelacion forbidden ruido mute not prohibited
🎵 musical note nota sound
🎶 musical notes notas musicales sound
🎤 microphone microfono entretenimiento karaoke music sing sound
🎧️ headphone auricular cascos earbud sound
🎸 guitar guitarra instrumento musical strat
🎹 musical keyboard teclado instrumento piano
📱 mobile phone telefono movil celular cell communication telephone
📞 telephone receiver auricular telefono comunicacion communication voip
🔋 battery pila bateria
🔌 electric plug enchufe electrico corriente electricidad electricity
🖥️ desktop computer ordenador sobremesa monitor
🖨️ printer impresora ordenador computer
⌨️ keyboard teclado ordenador computer
💾 floppy disk disquete disco computer
📷️ camera camara fotos photo selfie snap tbt trip video
🎥 movie camera camara cine bollywood entretenimiento cinema pelicula film
🎬️ clapper board claqueta cine action entretenimiento pelicula movie
📺️ television tv video
🔍️ magnifying glass tilted left lupa orientada hacia izquierda buscar lab
🕯️ candle vela luz light
📖 open book libro abierto education fantasy knowledge library novels reading
📚️ books libros education fantasy knowledge library novels reading school
📝 memo cuaderno notas comunicacion communication media notes pencil
📄 page facing up pagina hacia arriba anverso document documento paper
📰 newspaper periodico diario communication
🔖 bookmark marcapaginas marcador
💰️ money bag bolsa dinero dolares bank bet billion cash cost dollar gold
💵 dollar banknote billete dolar banco dinero currency money
💳️ credit card tarjeta credito bank cash charge money pay
🧾 receipt recibo contabilidad accounting prueba bookkeeping teneduria libros
📈 chart increasing grafica evolucion ascendente data grafico graph tendencia
📉 chart decreasing grafica evolucion descendente data grafico tendencia down
📊 bar chart grafico barras data graph
✉️ envelope sobre carta mail correo email letter
📧 mail correo electronico comunicacion email letter sobre
📨 incoming envelope sobre entrante carta delivering comunicacion mail correo
📤️ outbox tray bandeja salida comunicacion email correo letter enviado sent
📥️ inbox tray bandeja entrada comunicacion email correo letter recibido
📦️ package paquete caja box communication delivery parcel shipping
📬️ open mailbox raised flag buzon abierto bandera levantada contenido
✏️ pencil lapiz escolar escribir lapicero
🖊️ pen boligrafo ballpoint escribir
📁 file folder carpeta archivos
📂 open file folder carpeta archivos abierta
🗓️ spiral calendar calendario espiral pad
📋️ clipboard portapapeles do pinza list tabla notes
📍 round pushpin chincheta redonda location map
✂️ scissors tijeras cortar cut herramienta cutting paper tool
🗑️ wastebasket papelera basura can cubo garbage trash
🔒️ locked candado cerrado closed cerrar private
🔓️ unlocked candado abierto cracked abrir open
🔑 key llave contrasena keys lock major password unlock
🔨 hammer martillo herramienta home improvement repairs tool
🛠️ hammer wrench martillo llave inglesa herramienta spanner tool
🔧 wrench llave inglesa herramienta home improvement spanner tool
⚙️ gear engranaje herramienta cog cogwheel tool
🧰 toolbox caja herramientas armario chest mecanico mechanic red
🔗 link eslabon links
🧪 test tube tubo ensayo ciencia chemist experimento chemistry laboratorio
🔬 microscope microscopio instrumento experiment laboratorio science tool
💉 syringe jeringuilla aguja doctor jeringa flu medicina medicine medico
💊 pill pildora comprimido doctor medicina drugs medico medicated pastilla
🩹 adhesive bandage tirita aposito
🚪 door puerta back closet front
🛏️ bed cama dormir hotel sleep
🛒 shopping cart carrito compra carro trolley supermercado
🧹 broom escoba barrer cleaning bruja sweeping fregar witch
🧯 fire extinguisher extintor apagar extinguir incendio quench
# Symbols
🚫 prohibited prohibido entrar entry no forbidden pasar prohibicion not smoke
⛔️ no entry direccion prohibida do prohibido senal fail forbidden not pass
❌️ cross mark marca cruz cancelar tachado tachar multiplication multiply
⭕️ hollow red circle circulo rojo hueco aro heavy large
❗️ red exclamation mark exclamacion roja puntuacion signo punctuation
‼️ double exclamation mark exclamacion doble puntuacion bangbang sorpresa
⁉️ exclamation question mark exclamacion interrogacion interrobang
✔️ check mark marca verificacion seleccion checked checkmark done heavy tick
☑️ check box casilla marca verificacion ballot seleccion checked done off
➖️ minus menos resta heavy signo math
➗️ divide division signo heavy math
✖️ multiply multiplicacion cancelar marca multiplication prohibido sign
♾️ infinity infinito ilimitado forever siempre unbounded universal
♻️ recycling symbol simbolo reciclaje recycle reciclar senal universal
⬆️ up arrow flecha hacia arriba direccion cardinal direction norte north
⬇️ down arrow flecha hacia abajo direccion cardinal direction sur south
➡️ right arrow flecha hacia derecha direccion cardinal este direction east
⬅️ left arrow flecha hacia izquierda cardinal oeste direction west
↩️ right arrow curving left flecha derecha curvandose izquierda direccion
🔄 counterclockwise arrows button flechas sentido antihorario direccion again
🔁 repeat button repetir flechas arrow repeticion clockwise
▶️ play button reproducir boton reproduccion arrow flecha triangulo right
⏸️ pause button pausa barras boton vertical double
⏹️ stop button detener boton cuadrado square parar
⏩️ fast forward button avance rapido avanzar arrow doble flecha double
🆗 ok button boton okay
🆕 new button boton nuevo
🆘 sos button simbolo socorro ayuda help
🔝 top arrow flecha arriba hacia homie up
🔜 soon arrow flecha brb derecha omw
ℹ️ information informacion
#️⃣ keycap teclas
0️⃣ keycap tecla cero zero
4️⃣ keycap tecla cuatro four
5️⃣ keycap tecla cinco five
6️⃣ keycap tecla seis six
7️⃣ keycap tecla siete seven
8️⃣ keycap tecla ocho eight
9️⃣ keycap tecla nueve nine
🔟 keycap 10 teclas
🟢 green circle circulo verde
🟡 yellow circle circulo amarillo
🟠 orange circle circulo naranja
🟣 purple circle circulo morado lila purpura
⚫️ black circle circulo negro geometria geometric
🟩 green square cuadrado verde
🟥 red square cuadrado rojo card penalty
☮️ peace symbol simbolo paz healing peaceful
♿️ wheelchair symbol simbolo silla ruedas acceso access senal handicap
™️ trade mark simbolo marca comercial tm trademark
©️ copyright simbolo
# Flags
🏁 chequered flag bandera cuadros checkered carreras finish deporte motor
🚩 triangular flag bandera construction localizacion informativa golf post
🏳️‍🌈 rainbow flag bandera arcoiris bisexual gay genderqueer glbt glbtq
🇪🇨 flag ecuador bandera
🇨🇴 flag colombia bandera
🇵🇪 flag peru bandera
🇦🇷 flag argentina bandera
🇧🇷 flag brazil bandera brasil
🇨🇱 flag chile bandera cl
🇲🇽 flag mexico bandera mx
🇻🇪 flag venezuela bandera
🇺🇸 flag united states bandera estados unidos us
🇨🇦 flag canada bandera
🇪🇸 flag spain bandera espana
🇫🇷 flag france bandera francia
🇩🇪 flag germany bandera alemania
🇮🇹 flag italy bandera italia
🇬🇧 flag united kingdom bandera reino unido gb
🇯🇵 flag japan bandera japon jp
🇪🇺 flag european union bandera
";

#[cfg(test)]
mod tests {
    use super::*;

    fn found(query: &str) -> Vec<String> {
        rows(query, &[], 0)
            .into_iter()
            .filter_map(|row| match row {
                Row::Emoji(emoji) => Some(emoji),
                Row::Title(_) => None,
            })
            .flatten()
            .map(|emoji| emoji.to_string())
            .collect()
    }

    #[test]
    fn the_table_reads_whole() {
        assert_eq!(groups().count(), 9);
        let lines = TABLE.lines().filter(|line| !line.starts_with("# ")).count();
        assert_eq!(groups().flat_map(|(_, emoji)| emoji).count(), lines);
        // The server takes 16 UTF-16 units at most.
        assert!(
            groups()
                .flat_map(|(_, emoji)| emoji)
                .all(|(emoji, names)| { emoji.encode_utf16().count() <= 16 && !names.is_empty() })
        );
        for quick in QUICK {
            assert!(
                groups()
                    .flat_map(|(_, emoji)| emoji)
                    .any(|(emoji, _)| emoji == quick)
            );
        }
    }

    #[test]
    fn hands_and_people_take_a_tone() {
        assert_eq!(toned("👋", 0), "👋");
        assert_eq!(toned("👋", 1), "👋🏻");
        // Its variation selector gives way to the tone.
        assert_eq!(toned("👍\u{fe0f}", 5), "👍🏿");
        assert_eq!(toned("🎉", 3), "🎉");
        let all: HashSet<&str> = groups()
            .flat_map(|(_, emoji)| emoji)
            .map(|it| it.0)
            .collect();
        for emoji in TONED.split_whitespace() {
            assert!(all.contains(emoji), "{emoji}");
            assert!(toned(emoji, 5).encode_utf16().count() <= 16, "{emoji}");
        }
    }

    #[test]
    fn they_are_found_in_both_languages_once_each() {
        for query in ["thumbs up", "pulgar", "PULGAR arriba"] {
            assert_eq!(found(query).iter().filter(|e| *e == QUICK[0]).count(), 1);
        }
        assert!(found("corazón").contains(&QUICK[1].to_owned()));
        assert!(found("zzzz").is_empty());
    }
}
