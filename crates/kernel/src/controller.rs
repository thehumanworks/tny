use anyhow::{Result, bail, ensure};
use mlua::{ChunkMode, Function, HookTriggers, Lua, LuaOptions, LuaSerdeExt, StdLib, VmState};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU32, Ordering};

pub const DEFAULT: &str = include_str!("controller.lua");
const LIMIT: usize = 64 * 1024;

#[derive(Serialize)]
pub struct Event<'a> {
    pub kind: &'a str,
    pub step: usize,
    pub model: &'a str,
    pub remote: bool,
    pub text: &'a str,
    pub commands: &'a [&'a str],
    pub outputs: &'a [&'a str],
}

#[derive(Debug, PartialEq)]
pub enum Decision {
    Infer(String),
    Run {
        commands: Vec<String>,
        parallel: bool,
    },
    Answer(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    infer: Option<bool>,
    context: Option<String>,
    run: Option<Vec<String>>,
    parallel: Option<bool>,
    answer: Option<String>,
}

pub fn decide(source: &str, event: &Event<'_>) -> Result<Decision> {
    ensure!(source.len() <= LIMIT, "controller exceeds 64 KiB");
    let lua = Lua::new_with(
        StdLib::MATH | StdLib::STRING | StdLib::TABLE | StdLib::UTF8,
        LuaOptions::default(),
    )?;
    lua.set_memory_limit(16 * 1024 * 1024)?;
    for key in [
        "dofile",
        "loadfile",
        "load",
        "print",
        "warn",
        "pcall",
        "xpcall",
        "collectgarbage",
        "setmetatable",
    ] {
        lua.globals().raw_remove(key)?;
    }
    let fuel = AtomicU32::new(100);
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(5000),
        move |_, _| {
            if fuel.fetch_sub(1, Ordering::Relaxed) <= 1 {
                return Err(mlua::Error::runtime("controller instruction limit"));
            }
            Ok(VmState::Continue)
        },
    )?;
    let step: Function = lua
        .load(source)
        .set_mode(ChunkMode::Text)
        .set_name("harness")
        .eval()?;
    let result = step.call(lua.to_value(event)?)?;
    let plan: Plan = lua.from_value(result)?;
    let proposed = event.commands.len();
    let result = match (
        plan.infer,
        plan.run,
        plan.answer,
        plan.context,
        plan.parallel,
    ) {
        (Some(true), None, None, context, None) if proposed == 0 => {
            let context = context.unwrap_or_default();
            ensure!(context.len() <= LIMIT, "oversize controller context");
            Decision::Infer(context)
        }
        (None, Some(commands), None, None, parallel) if !commands.is_empty() => {
            ensure!(
                proposed == 0 || proposed == commands.len(),
                "preserve terminal call count"
            );
            ensure!(
                commands.len() <= 32
                    && commands
                        .iter()
                        .all(|s| !s.trim().is_empty() && !s.contains('\0') && s.len() <= LIMIT),
                "invalid terminal batch"
            );
            Decision::Run {
                commands,
                parallel: parallel.unwrap_or(false),
            }
        }
        (None, None, Some(answer), None, None) if proposed == 0 => Decision::Answer(answer),
        _ => {
            bail!("expected exactly one of infer, run or answer and a run for every terminal call")
        }
    };
    Ok(result)
}

pub fn validate(source: &str) -> Result<()> {
    for (kind, has_calls) in [
        ("start", false),
        ("reply", true),
        ("results", false),
        ("reply", false),
    ] {
        let calls: &[&str] = if has_calls { &["pwd", "date"] } else { &[] };
        decide(
            source,
            &Event {
                kind,
                step: 1,
                model: "test",
                remote: false,
                text: "check",
                commands: calls,
                outputs: &[],
            },
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_real_contract_before_install() {
        validate(DEFAULT).unwrap();
        for source in [
            "while true do end",
            "return function() return io.open('x') end",
            "return function() return {infer=true,answer=''} end",
            "return function() return {run={'true'}} end",
            "return function() return {answer=string.rep('a', 20000000)} end",
        ] {
            assert!(validate(source).is_err(), "{source}");
        }
    }
}
