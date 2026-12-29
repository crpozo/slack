//! The business case of an opportunity: what it costs, what it gives back and when, in three
//! scenarios, and the presentation to decide it. Every figure of a slide is the one of the
//! table: both come from [`Model`].

use serde::{Deserialize, Serialize};

use super::Slide;
use super::text::{cents, money, round};
use crate::apps::insights::plain;

const MOST: f64 = 1e12;
pub const MAX_BENEFITS: usize = 12;

/// The formulas, to show them beside the numbers.
pub const FORMULAS: [&str; 5] = [
    "Beneficio del mes m = suma de beneficios mensuales × factor del escenario × min(1, m ÷ meses de adopción)",
    "Costo total = inversión inicial + costo recurrente mensual × horizonte en meses",
    "Beneficio neto = beneficio total − costo total",
    "ROI = beneficio neto ÷ costo total",
    "Recuperación = primer mes en que el neto acumulado es cero o más",
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Benefit {
    pub name: String,
    /// Each month.
    pub monthly: f64,
}

/// How much of the benefits each scenario gets: 1 is all of them.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shares {
    #[serde(rename = "conservador")]
    pub careful: f64,
    pub base: f64,
    #[serde(rename = "optimista")]
    pub hopeful: f64,
}

impl Default for Shares {
    fn default() -> Self {
        Self {
            careful: 0.6,
            base: 1.,
            hopeful: 1.25,
        }
    }
}

/// What is supposed. It is kept in the opportunity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Inputs {
    pub currency: String,
    /// Whole months.
    pub horizon_months: f64,
    /// Once, at the start.
    pub investment: f64,
    /// Each month from then on.
    pub recurring_monthly: f64,
    /// What they spend today: only to tell it.
    pub current_monthly_cost: f64,
    pub benefits: Vec<Benefit>,
    /// Whole months until the benefits are whole. 0: from the first one.
    pub ramp_months: f64,
    pub scenarios: Shares,
}

impl Default for Inputs {
    fn default() -> Self {
        Self {
            currency: "USD".into(),
            horizon_months: 24.,
            investment: 0.,
            recurring_monthly: 0.,
            current_monthly_cost: 0.,
            benefits: vec![Benefit {
                name: "Ahorro o ingreso adicional".into(),
                monthly: 0.,
            }],
            ramp_months: 3.,
            scenarios: Shares::default(),
        }
    }
}

impl Inputs {
    /// Whether the server would take them.
    pub fn is_valid(&self) -> bool {
        let sums = [
            self.investment,
            self.recurring_monthly,
            self.current_monthly_cost,
        ];
        let sum = |it: &f64| (0. ..=MOST).contains(it);
        let named = |it: &Benefit| {
            let units = it.name.trim().encode_utf16().count();
            (1..=120).contains(&units) && sum(&it.monthly)
        };
        let Shares {
            careful,
            base,
            hopeful,
        } = self.scenarios;
        self.currency.trim().encode_utf16().count() == 3
            && self.horizon_months.fract() == 0.
            && (1. ..=120.).contains(&self.horizon_months)
            && self.ramp_months.fract() == 0.
            && (0. ..=60.).contains(&self.ramp_months)
            && sums.iter().all(sum)
            && self.benefits.len() <= MAX_BENEFITS
            && self.benefits.iter().all(named)
            && [careful, base, hopeful]
                .iter()
                .all(|it| (0. ..=5.).contains(it))
    }

    fn monthly(&self) -> f64 {
        self.benefits.iter().map(|it| it.monthly).sum()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scenario {
    pub share: f64,
    pub benefit: f64,
    pub cost: f64,
    pub net: f64,
    /// Out of a hundred. `None`: it costs nothing.
    pub roi: Option<f64>,
    /// The first month that owes nothing. `None`: none of these.
    pub payback: Option<usize>,
    /// What there is at the end of each month, from the month 0: the investment.
    pub so_far: Vec<f64>,
}

impl Scenario {
    fn of(inputs: &Inputs, share: f64) -> Self {
        let monthly = inputs.monthly();
        let mut so_far = vec![cents(-inputs.investment)];
        let mut benefit = 0.;
        let mut payback = (inputs.investment == 0.).then_some(0);
        for month in 1..=inputs.horizon_months as usize {
            let ramp = match inputs.ramp_months > 0. {
                true => (month as f64 / inputs.ramp_months).min(1.),
                false => 1.,
            };
            let gained = monthly * share * ramp;
            benefit += gained;
            let now = so_far[month - 1] + gained - inputs.recurring_monthly;
            so_far.push(cents(now));
            if payback.is_none() && now >= 0. {
                payback = Some(month);
            }
        }
        let cost = inputs.investment + inputs.recurring_monthly * inputs.horizon_months;
        let net = benefit - cost;
        Self {
            share,
            benefit: cents(benefit),
            cost: cents(cost),
            net: cents(net),
            roi: (cost > 0.).then(|| round(net / cost * 1000.) / 10.),
            payback,
            so_far,
        }
    }

    /// `91.7%`
    pub fn roi_label(&self) -> String {
        self.roi
            .map_or_else(|| "—".into(), |roi| format!("{}%", plain(roi)))
    }

    /// `mes 6`
    pub fn payback_label(&self) -> String {
        self.payback
            .map_or_else(|| "fuera del horizonte".into(), |it| format!("mes {it}"))
    }
}

pub struct Model {
    pub inputs: Inputs,
    pub monthly: f64,
    pub careful: Scenario,
    pub base: Scenario,
    pub hopeful: Scenario,
}

impl Model {
    /// `None`: something supposed is out of range.
    pub fn new(inputs: Inputs) -> Option<Self> {
        inputs.is_valid().then(|| {
            let shares = inputs.scenarios;
            Self {
                monthly: cents(inputs.monthly()),
                careful: Scenario::of(&inputs, shares.careful),
                base: Scenario::of(&inputs, shares.base),
                hopeful: Scenario::of(&inputs, shares.hopeful),
                inputs,
            }
        })
    }

    pub fn scenarios(&self) -> [(&'static str, &Scenario); 3] {
        [
            ("Conservador", &self.careful),
            ("Base", &self.base),
            ("Optimista", &self.hopeful),
        ]
    }

    pub fn money(&self, amount: f64) -> String {
        money(amount, &self.inputs.currency)
    }

    /// The ten slides to decide it. `criteria` and `next_step` are the opportunity's.
    pub fn deck(&self, account: &str, name: &str, criteria: &str, next_step: &str) -> Vec<Slide> {
        let Self { inputs, base, .. } = self;
        let months = plain(inputs.horizon_months);
        let investment = self.money(inputs.investment);
        let recurring = self.money(inputs.recurring_monthly);
        let slide = |title: &str, bullets: Vec<String>, notes: &str| Slide {
            title: title.to_owned(),
            bullets,
            notes: notes.to_owned(),
            table: Vec::new(),
        };
        let now = match inputs.current_monthly_cost > 0. {
            true => format!(
                "Costo mensual de la situación actual: {}",
                self.money(inputs.current_monthly_cost)
            ),
            false => "Costo de la situación actual: por documentar con el cliente".into(),
        };
        let criteria = (!criteria.is_empty()).then(|| format!("Criterios de decisión: {criteria}"));
        let benefits = inputs.benefits.iter();
        let benefits = benefits.map(|it| format!("{}: {} al mes", it.name, self.money(it.monthly)));
        let ramp = match inputs.ramp_months > 0. {
            true => format!(
                "Adopción gradual: beneficio completo desde el mes {}",
                plain(inputs.ramp_months)
            ),
            false => "Beneficio completo desde el primer mes".into(),
        };
        let supposed = [
            format!("Total estimado: {} al mes", self.money(self.monthly)),
            ramp,
        ];
        let head = [
            "Escenario",
            "Beneficio logrado",
            "Beneficio",
            "Costo",
            "Neto",
            "ROI",
            "Recuperación",
        ];
        let rows = self.scenarios().map(|(name, it)| {
            vec![
                name.to_owned(),
                format!("{}%", plain(round(it.share * 100.))),
                self.money(it.benefit),
                self.money(it.cost),
                self.money(it.net),
                it.roi_label(),
                it.payback_label(),
            ]
        });
        let head = head.map(str::to_owned).to_vec();
        let last = base.so_far.last().copied().unwrap_or(base.net);
        let next_step = match next_step {
            "" => "Próximo paso: por acordar".to_owned(),
            step => format!("Próximo paso: {step}"),
        };
        vec![
            slide(
                &format!("{name}: caso de negocio"),
                vec![
                    account.to_owned(),
                    format!("Horizonte de análisis: {months} meses"),
                ],
                "Portada. Decisión que se pide al final.",
            ),
            slide(
                "Resumen para decidir",
                vec![
                    format!(
                        "Beneficio neto esperado: {} en {months} meses (escenario base)",
                        self.money(base.net)
                    ),
                    format!(
                        "ROI: {} · Recuperación de la inversión: {}",
                        base.roi_label(),
                        base.payback_label()
                    ),
                    format!(
                        "Inversión inicial: {investment} · Costo recurrente: {recurring} al mes"
                    ),
                ],
                "Las cifras salen del modelo; los supuestos están en la diapositiva 5.",
            ),
            slide(
                "Situación actual",
                [now].into_iter().chain(criteria).collect(),
                "",
            ),
            slide(
                "Inversión y costos",
                vec![
                    format!("Inversión inicial (única): {investment}"),
                    format!("Costo recurrente: {recurring} al mes"),
                    format!("Costo total en {months} meses: {}", self.money(base.cost)),
                ],
                FORMULAS[1],
            ),
            slide(
                "Beneficios y supuestos",
                benefits.chain(supposed).collect(),
                "Supuestos editables: cada uno debe validarse con el cliente.",
            ),
            Slide {
                table: [head].into_iter().chain(rows).collect(),
                ..slide(
                    "Escenarios",
                    Vec::new(),
                    "El factor es la parte de los beneficios estimados que se logra en cada \
                     escenario.",
                )
            },
            slide(
                "Recuperación de la inversión",
                vec![
                    format!("Escenario base: {}", base.payback_label()),
                    format!(
                        "Conservador: {} · Optimista: {}",
                        self.careful.payback_label(),
                        self.hopeful.payback_label()
                    ),
                    format!("Neto acumulado al mes {months}: {}", self.money(last)),
                ],
                FORMULAS[4],
            ),
            slide(
                "Cómo se calcula",
                FORMULAS.map(str::to_owned).to_vec(),
                "Transparencia del modelo: las mismas fórmulas del sistema.",
            ),
            slide(
                "Riesgos y qué validar",
                vec![
                    "Validar con el cliente cada beneficio mensual y su línea base".into(),
                    "Confirmar el tiempo de adopción con el equipo que lo usará".into(),
                    format!(
                        "Si solo se logra el {}% del beneficio: neto de {}",
                        plain(round(self.careful.share * 100.)),
                        self.money(self.careful.net)
                    ),
                ],
                "",
            ),
            slide(
                "Decisión y próximos pasos",
                vec![
                    format!("Aprobar una inversión de {investment} más {recurring} al mes"),
                    next_step,
                ],
                "",
            ),
        ]
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn benefit(name: &str, monthly: f64) -> Benefit {
        Benefit {
            name: name.into(),
            monthly,
        }
    }

    /// The demo's.
    pub fn demo() -> Inputs {
        Inputs {
            investment: 84_000.,
            recurring_monthly: 2_500.,
            current_monthly_cost: 14_000.,
            benefits: vec![
                benefit("Menos errores en pedidos", 6_200.),
                benefit("Horas liberadas", 4_300.),
                benefit("Pedidos adicionales", 3_500.),
            ],
            ramp_months: 4.,
            ..Inputs::default()
        }
    }

    #[test]
    fn benefits_grow_and_costs_add_up() {
        let inputs = Inputs {
            horizon_months: 12.,
            investment: 12_000.,
            recurring_monthly: 500.,
            benefits: vec![benefit("a", 2_000.), benefit("b", 1_000.)],
            ramp_months: 2.,
            scenarios: Shares {
                careful: 0.5,
                base: 1.,
                hopeful: 1.5,
            },
            ..Inputs::default()
        };
        let model = Model::new(inputs).unwrap();
        let base = &model.base;
        // The first month at half (1,500), and then eleven at 3,000.
        assert_eq!(base.benefit, 34_500.);
        assert_eq!(base.cost, 18_000.);
        assert_eq!(base.net, 16_500.);
        assert_eq!(base.roi_label(), "91.7%");
        // -12,000 and +1,000, and then +2,500 a month: nothing is owed from the sixth.
        assert_eq!(base.so_far[1], -11_000.);
        assert_eq!(base.payback, Some(6));
        assert_eq!(base.so_far[12], base.net);
        assert_eq!(model.careful.payback, None);
        assert!(model.hopeful.net > base.net);
    }

    #[test]
    fn what_is_out_of_range_has_no_model() {
        assert!(demo().is_valid());
        let without = |change: fn(&mut Inputs)| {
            let mut inputs = demo();
            change(&mut inputs);
            Model::new(inputs).is_none()
        };
        assert!(without(|it| it.horizon_months = 0.));
        assert!(without(|it| it.horizon_months = 121.));
        assert!(without(|it| it.investment = -1.));
        assert!(without(|it| it.currency = "US".into()));
        assert!(without(|it| it.benefits[0].name = "  ".into()));
        assert!(without(|it| it.scenarios.base = 5.1));
        assert!(!without(|it| it.benefits.clear()));
    }

    #[test]
    fn the_deck_says_the_figures_of_the_model() {
        let model = Model::new(demo()).unwrap();
        let deck = model.deck("Acme", "Pedidos", "", "");
        assert_eq!(deck.len(), 10);
        let all = serde_json::to_string(&deck).unwrap();
        for figure in [
            model.money(model.base.net),
            model.base.roi_label(),
            model.base.payback_label(),
            "Próximo paso: por acordar".into(),
        ] {
            assert!(all.contains(&figure), "{figure}");
        }
        assert_eq!(deck[5].table.len(), 4);
        assert_eq!(deck[2].bullets.len(), 1);
        let deck = model.deck("Acme", "Pedidos", "Sin atrasos", "Firmar");
        assert_eq!(deck[2].bullets[1], "Criterios de decisión: Sin atrasos");
        assert_eq!(deck[9].bullets[1], "Próximo paso: Firmar");
    }

    #[test]
    fn it_is_kept_as_the_web_does() {
        let kept = serde_json::to_value(demo()).unwrap();
        assert_eq!(kept["horizonMonths"], 24.);
        assert_eq!(kept["scenarios"]["conservador"], 0.6);
        let read: Inputs = serde_json::from_value(kept).unwrap();
        assert_eq!(read, demo());
    }
}
