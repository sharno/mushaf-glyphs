//! `key=value` settings shared by the tools: the judge's limits and the
//! fitter's parameters. Each key is one row of a table.

use crate::cut;
use crate::fit::{PARAMS, Params};
use crate::judge::{LIMITS, LOOSE, Limits, MAX_SHIFT};
use anyhow::{Context, Result, bail, ensure};

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub limits: Limits,
    pub params: Params,
    /// Cut letter groups at their connections before fitting.
    pub cut: Option<cut::Settings>,
}
pub const DEFAULT: Settings = Settings { limits: LIMITS, params: PARAMS, cut: None };

type Set = fn(Settings, &str) -> Result<Settings>;

/// A named way to build an archive: the keys its fit cache is made with
/// (`encode fit=NAME`) and the keys it is packed and verified at
/// (`pack`/`verify preset=NAME`). Sizes and what each looks like are in
/// README.md; builds are deterministic, so a preset rebuilds its measured
/// archive byte for byte.
pub struct Preset {
    pub name: &'static str,
    pub fit: &'static str,
    pub pack: &'static str,
}
const BASE: &str = "limits=loose share=0.15 min=0.4 max=0.9 cut=on";
pub const PRESETS: &[Preset] = &[
    // Accepted by the user (2026-12-19), judged on a phone at full width.
    Preset { name: "faithful", fit: "shift=1 join=0.25", pack: "shift=1 join=0.25" },
    Preset { name: "compact", fit: "shift=1 join=0.5", pack: "shift=1 join=0.5" },
    Preset { name: "small", fit: "shift=1 join=0.5", pack: "shift=2 join=0.5" },
    Preset { name: "smallest", fit: "shift=1 join=0.5", pack: "shift=2 join=0.5 stroke_abs=1 run=6" },
];

/// `keys` of the preset named `v` after `BASE`, applied on top of `s`.
fn preset(s: Settings, v: &str, keys: fn(&Preset) -> &'static str) -> Result<Settings> {
    let p = PRESETS.iter().find(|p| p.name == v).with_context(|| format!("presets: {}", PRESETS.iter().map(|p| p.name).collect::<Vec<_>>().join(" ")))?;
    let keys: Vec<String> = BASE.split(' ').chain(keys(p).split(' ')).map(String::from).collect();
    apply(s, &keys)
}

const KEYS: &[(&str, Set)] = &[
    ("preset", |s, v| preset(s, v, |p| p.pack)),
    ("fit", |s, v| preset(s, v, |p| p.fit)),
    ("limits", |s, v| {
        let limits = match v {
            "strict" => LIMITS,
            "loose" => LOOSE,
            _ => bail!("limits is strict or loose"),
        };
        // A preset keeps an explicit shift given before it.
        Ok(Settings { limits: Limits { shift_px: s.limits.shift_px, ..limits }, ..s })
    }),
    ("shift", |s, v| {
        let shift_px: f32 = v.parse()?;
        ensure!(shift_px > 0. && shift_px <= MAX_SHIFT, "shift is in (0, {MAX_SHIFT}] px");
        Ok(Settings { limits: Limits { shift_px, ..s.limits }, ..s })
    }),
    ("mark_shift", |s, v| {
        let px: f32 = v.parse()?;
        ensure!(px > 0. && px <= MAX_SHIFT, "mark_shift is in (0, {MAX_SHIFT}] px");
        Ok(Settings { limits: Limits { mark_shift_px: Some(px), ..s.limits }, ..s })
    }),
    ("stroke", |s, v| Ok(Settings { limits: Limits { stroke_rel: v.parse()?, ..s.limits }, ..s })),
    ("stroke_abs", |s, v| Ok(Settings { limits: Limits { stroke_abs_px: v.parse()?, ..s.limits }, ..s })),
    ("run", |s, v| Ok(Settings { limits: Limits { stroke_run: v.parse()?, ..s.limits }, ..s })),
    ("bend", |s, v| Ok(Settings { limits: Limits { bend_px: v.parse()?, ..s.limits }, ..s })),
    ("wobble", |s, v| {
        let wobble_px = match v {
            "off" => None,
            _ => {
                let w: f32 = v.parse()?;
                ensure!(w > 0., "wobble is off or a positive px");
                Some(w)
            }
        };
        Ok(Settings { limits: Limits { wobble_px, ..s.limits }, ..s })
    }),
    ("join", |s, v| {
        let join_px = match v {
            "off" => None,
            _ => {
                let j: f32 = v.parse()?;
                ensure!(j > 0., "join is off or a positive px");
                Some(j)
            }
        };
        Ok(Settings { limits: Limits { join_px, ..s.limits }, ..s })
    }),
    ("share", |s, v| Ok(Settings { params: Params { width_share: v.parse()?, ..s.params }, ..s })),
    ("min", |s, v| Ok(Settings { params: Params { min_tol: v.parse()?, ..s.params }, ..s })),
    ("max", |s, v| Ok(Settings { params: Params { max_tol: v.parse()?, ..s.params }, ..s })),
    ("rounds", |s, v| Ok(Settings { params: Params { rounds: v.parse()?, ..s.params }, ..s })),
    ("smooth", |s, v| Ok(Settings { params: Params { smooth: v.parse()?, ..s.params }, ..s })),
    ("length", |s, v| Ok(Settings { params: Params { length_weight: v.parse()?, ..s.params }, ..s })),
    ("snap", |s, v| Ok(Settings { params: Params { snap_share: v.parse()?, ..s.params }, ..s })),
    ("prune", |s, v| Ok(Settings { params: Params { prune: v.parse()?, ..s.params }, ..s })),
    ("cut", |s, v| {
        let cut = match v {
            "on" => Some(cut::SETTINGS),
            "off" => None,
            _ => bail!("cut is on or off"),
        };
        Ok(Settings { cut, ..s })
    }),
];

pub fn keys() -> impl Iterator<Item = &'static str> {
    KEYS.iter().map(|k| k.0)
}

/// Applies settings keys only, on top of `s`.
fn apply(s: Settings, keys: &[String]) -> Result<Settings> {
    let (s, rest) = parse_from(s, keys)?;
    match rest.first() {
        Some((k, _)) => bail!("{k} is not a settings key"),
        None => Ok(s),
    }
}

/// Applies every known `key=value` in order; returns the others for the
/// caller's own keys.
pub fn parse(args: &[String]) -> Result<(Settings, Vec<(&str, &str)>)> {
    parse_from(DEFAULT, args)
}

fn parse_from(start: Settings, args: &[String]) -> Result<(Settings, Vec<(&str, &str)>)> {
    args.iter().try_fold((start, Vec::new()), |(s, mut rest), kv| {
        let (k, v) = kv.split_once('=').with_context(|| format!("{kv} is not key=value"))?;
        match KEYS.iter().find(|row| row.0 == k) {
            Some((_, set)) => Ok((set(s, v).with_context(|| format!("{k}={v}"))?, rest)),
            None => {
                rest.push((k, v));
                Ok((s, rest))
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split(' ').map(String::from).collect()
    }

    #[test]
    fn every_preset_is_its_keys() {
        PRESETS.iter().for_each(|p| {
            [(format!("preset={}", p.name), p.pack), (format!("fit={}", p.name), p.fit)].into_iter().for_each(|(named, keys)| {
                let (named, listed) = (args(&named), args(&format!("{BASE} {keys}")));
                let (by_name, by_keys) = (parse(&named).unwrap(), parse(&listed).unwrap());
                assert_eq!(format!("{:?}", by_name.0), format!("{:?}", by_keys.0), "{}", p.name);
                assert!(by_name.1.is_empty() && by_keys.1.is_empty(), "{}", p.name);
            });
        });
    }

    #[test]
    fn unknown_preset_fails() {
        assert!(parse(&args("preset=tiny")).is_err());
    }
}
