//! The business case of an opportunity: what is supposed, which is all changed here, and what
//! comes of it as it is written. The presentation comes from the same numbers.

use gpui::{
    AppContext as _, Context, Div, Entity, EventEmitter, FontWeight, IntoElement,
    ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};
use gpui_base::input::{Input, InputEvent, InputState};
use slack_core::apps::insights::plain;
use slack_core::apps::sales::roi::{Benefit, FORMULAS, Inputs, MAX_BENEFITS, Model, Shares};
use slack_core::apps::sales::text::{number, round};
use slack_core::apps::sales::{Opportunity, Record};

use super::slides::SlidesEditor;
use super::work::{Work, change};
use super::{Said, parts};
use crate::assets::Icon;
use crate::theme::{self, color};
use crate::ui::kit;

struct Gain {
    name: Entity<InputState>,
    monthly: Entity<InputState>,
    _typing: [Subscription; 2],
}

pub struct RoiSheet {
    work: Entity<Work>,
    opportunity: Opportunity,
    /// What it is called in the presentation.
    account: String,
    inputs: Inputs,
    /// `None`: something is out of range.
    model: Option<Model>,
    investment: Entity<InputState>,
    recurring: Entity<InputState>,
    current: Entity<InputState>,
    horizon: Entity<InputState>,
    ramp: Entity<InputState>,
    currency: Entity<InputState>,
    /// Out of a hundred: careful, base and hopeful.
    shares: [Entity<InputState>; 3],
    gains: Vec<Gain>,
    /// The presentation, until something changes.
    deck: Option<Entity<SlidesEditor>>,
    formulas: bool,
    busy: bool,
    scroll: ScrollHandle,
    _typing: Vec<Subscription>,
}

impl EventEmitter<Said> for RoiSheet {}

impl RoiSheet {
    pub fn new(
        work: Entity<Work>,
        opportunity: Opportunity,
        account: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let inputs = opportunity.roi.clone().unwrap_or_else(|| Inputs {
            currency: opportunity.currency.clone(),
            investment: opportunity.amount,
            ..Inputs::default()
        });
        let mut field = |value: &str| kit::input("", value, window, cx);
        let (investment, recurring, current, horizon, ramp) = (
            field(&plain(inputs.investment)),
            field(&plain(inputs.recurring_monthly)),
            field(&plain(inputs.current_monthly_cost)),
            field(&plain(inputs.horizon_months)),
            field(&plain(inputs.ramp_months)),
        );
        let currency = field(&inputs.currency);
        let Shares {
            careful,
            base,
            hopeful,
        } = inputs.scenarios;
        let shares = [careful, base, hopeful].map(|share| field(&plain(round(share * 100.))));
        let all = [
            &investment,
            &recurring,
            &current,
            &horizon,
            &ramp,
            &currency,
        ];
        let all = all.into_iter().chain(&shares);
        let _typing = all.map(|input| Self::hears(input, cx)).collect();
        let gains = inputs.benefits.iter();
        let gains = gains.map(|benefit| Self::gain(benefit, window, cx));
        Self {
            gains: gains.collect(),
            work,
            opportunity,
            account,
            model: Model::new(inputs.clone()),
            inputs,
            investment,
            recurring,
            current,
            horizon,
            ramp,
            currency,
            shares,
            deck: None,
            formulas: false,
            busy: false,
            scroll: ScrollHandle::new(),
            _typing,
        }
    }

    fn hears(input: &Entity<InputState>, cx: &mut Context<Self>) -> Subscription {
        cx.subscribe(input, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.read(cx);
            }
        })
    }

    fn gain(benefit: &Benefit, window: &mut Window, cx: &mut Context<Self>) -> Gain {
        let name = kit::input("", &benefit.name, window, cx);
        let monthly = kit::input("", &plain(benefit.monthly), window, cx);
        Gain {
            _typing: [Self::hears(&name, cx), Self::hears(&monthly, cx)],
            name,
            monthly,
        }
    }

    /// Something is written: everything comes out again.
    fn read(&mut self, cx: &mut Context<Self>) {
        let value = |input: &Entity<InputState>| number(&input.read(cx).value());
        let [careful, base, hopeful] = &self.shares;
        let gains = self.gains.iter().map(|gain| Benefit {
            name: gain.name.read(cx).value().to_string(),
            monthly: value(&gain.monthly),
        });
        let currency = self.currency.read(cx).value().to_uppercase();
        self.inputs = Inputs {
            currency: currency.chars().take(3).collect(),
            horizon_months: round(value(&self.horizon)),
            investment: value(&self.investment),
            recurring_monthly: value(&self.recurring),
            current_monthly_cost: value(&self.current),
            benefits: gains.collect(),
            ramp_months: round(value(&self.ramp)),
            scenarios: Shares {
                careful: value(careful) / 100.,
                base: value(base) / 100.,
                hopeful: value(hopeful) / 100.,
            },
        };
        self.model = Model::new(self.inputs.clone());
        self.deck = None;
        cx.notify();
    }

    /// Whether the opportunity has other ones, or none yet.
    fn is_changed(&self) -> bool {
        self.opportunity.roi.as_ref() != Some(&self.inputs)
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.model.is_none() || !self.is_changed() {
            return;
        }
        self.busy = true;
        cx.notify();
        // As it is now: something else of it may have changed since this was opened.
        let (id, book) = (&self.opportunity.own.id, self.work.read(cx).book.as_ref());
        let now = book.and_then(|book| book.opportunity(id));
        let mut opportunity = now.unwrap_or(&self.opportunity).clone();
        opportunity.roi = Some(self.inputs.clone());
        let values = Record::Opportunity(opportunity).values();
        let api = self.work.read(cx).host.api.clone();
        let what = async move { api.save_sales_record(values).await };
        let work = self.work.clone();
        change(&work, what, window, cx, |this, done, _, cx| {
            this.busy = false;
            let says = match done {
                Ok(record) => {
                    if let Record::Opportunity(saved) = record {
                        this.opportunity = saved;
                    }
                    "Caso de negocio guardado en la oportunidad".to_owned()
                }
                Err(err) => err.message,
            };
            cx.emit(Said::Toast(says));
            cx.notify();
        });
    }

    fn make_deck(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(model) = &self.model else { return };
        let it = &self.opportunity;
        let slides = model.deck(&self.account, &it.name, &it.criteria, &it.next_step);
        let name = format!("Caso de negocio {}", self.account);
        let host = self.work.read(cx).host.clone();
        self.deck = Some(cx.new(|cx| SlidesEditor::new(host, name, slides, window, cx)));
        cx.notify();
    }

    // --- Drawing -------------------------------------------------------------------------

    fn field(label: &'static str, input: &Entity<InputState>, unit: &'static str) -> Div {
        let unit = (!unit.is_empty()).then(|| kit::small(unit).flex_none());
        let input = kit::boxed()
            .flex()
            .items_center()
            .gap_1()
            .child(div().flex_1().min_w_0().child(Input::new(input)))
            .children(unit);
        kit::field(label, input).min_w_0()
    }

    fn supposed(&self) -> Div {
        div()
            .grid()
            .grid_cols(3)
            .gap_2()
            .child(Self::field("Inversión inicial", &self.investment, ""))
            .child(Self::field("Costo recurrente al mes", &self.recurring, ""))
            .child(Self::field("Costo actual al mes", &self.current, ""))
            .child(Self::field("Horizonte", &self.horizon, "meses"))
            .child(Self::field("Adopción gradual", &self.ramp, "meses"))
            .child(Self::field("Moneda", &self.currency, ""))
    }

    fn benefits(&self, cx: &Context<Self>) -> Div {
        let gains = self.gains.iter().enumerate().map(|(ix, gain)| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    kit::boxed()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&gain.name)),
                )
                .child(
                    kit::boxed()
                        .flex_none()
                        .w(px(124.))
                        .child(Input::new(&gain.monthly)),
                )
                .child(
                    kit::tool(("less", ix), Icon::Close, "Quitar el beneficio").on_click(
                        cx.listener(move |this, _, _, cx| {
                            if ix < this.gains.len() {
                                this.gains.remove(ix);
                                this.read(cx);
                            }
                        }),
                    ),
                )
        });
        // The server takes no more.
        let more = (self.gains.len() < MAX_BENEFITS).then(|| {
            kit::link("more", "+ Agregar beneficio")
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .on_click(cx.listener(|this, _, window, cx| {
                    let benefit = Benefit {
                        name: "Nuevo beneficio".into(),
                        monthly: 0.,
                    };
                    this.gains.push(Self::gain(&benefit, window, cx));
                    this.read(cx);
                }))
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(gains)
            .child(div().flex().children(more))
    }

    fn scenarios(model: &Model) -> Div {
        const WIDTH: f32 = 104.;
        let head = parts::table_head(
            &[
                "Escenario",
                "Beneficio",
                "Costo",
                "Neto",
                "ROI",
                "Recuperación",
            ],
            WIDTH,
        );
        let rows = model.scenarios().map(|(name, it)| {
            let tone = if it.net >= 0. {
                theme::ACCENT
            } else {
                theme::DANGER
            };
            let payback = match it.payback {
                Some(month) => format!("Mes {month}"),
                None => "Fuera del horizonte".to_owned(),
            };
            let cells = [
                kit::strong(name),
                div().child(model.money(it.benefit)),
                div().child(model.money(it.cost)),
                kit::strong(model.money(it.net)).text_color(color(tone)),
                div().child(it.roi_label()),
                div().child(payback),
            ];
            parts::table_row(cells.map(IntoElement::into_any_element), WIDTH)
                .border_t_1()
                .border_color(color(theme::BORDER))
        });
        div()
            .px_3()
            .py_1()
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .child(head)
            .children(rows)
    }

    fn formulas(&self, cx: &Context<Self>) -> Div {
        let mark = if self.formulas { "▾" } else { "▸" };
        let open = kit::link("formulas", format!("{mark} Fórmulas"))
            .text_size(px(12.))
            .text_color(color(theme::MUTED))
            .font_weight(FontWeight::SEMIBOLD)
            .on_click(cx.listener(|this, _, _, cx| {
                this.formulas = !this.formulas;
                cx.notify();
            }));
        let lines = FORMULAS
            .iter()
            .filter(|_| self.formulas)
            .map(|line| kit::small(format!("• {line}")).pl_3());
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().flex().child(open))
            .children(lines)
    }
}

impl Render for RoiSheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let part = |name: &'static str, content: Div| {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(kit::strong(name))
                .child(content)
        };
        let [careful, base, hopeful] = &self.shares;
        let shares = div()
            .grid()
            .grid_cols(3)
            .gap_2()
            .child(Self::field("Conservador", careful, "%"))
            .child(Self::field("Base", base, "%"))
            .child(Self::field("Optimista", hopeful, "%"));
        let found = match &self.model {
            Some(model) => Self::scenarios(model),
            None => div()
                .text_color(color(theme::WARNING))
                .child("Revisa los supuestos: hay un valor fuera de rango."),
        };
        let make = (self.model.is_some() && self.deck.is_none()).then(|| {
            let make = kit::primary("deck", "Convertir en presentación de decisión")
                .on_click(cx.listener(|this, _, window, cx| this.make_deck(window, cx)));
            div().flex().child(make)
        });
        let demo = self.opportunity.own.demo;
        let body = div()
            .flex()
            .flex_col()
            .gap_4()
            .children(demo.then(|| div().flex().child(parts::demo_tag())))
            .child(part("Supuestos (editables)", self.supposed()))
            .child(part("Beneficios mensuales", self.benefits(cx)))
            .child(part("Escenarios: parte del beneficio que se logra", shares))
            .child(found)
            .child(self.formulas(cx))
            .children(make)
            .children(self.deck.clone());
        let changed = self.is_changed();
        let label = match changed {
            _ if self.busy => "Guardando…",
            true => "Guardar supuestos",
            false => "Guardado",
        };
        let save = kit::primary("save", label)
            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)));
        let off = self.busy || self.model.is_none() || !changed;
        kit::dialog(
            format!("Caso de negocio · {}", self.opportunity.name),
            760.,
            &self.scroll,
            body,
            vec![
                parts::cancel("Cerrar", cx),
                kit::off_if(off, save).into_any_element(),
            ],
            parts::closes(cx),
        )
    }
}
