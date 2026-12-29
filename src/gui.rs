//! Confirmation for desktop launches, which have no terminal on stdin.

use std::{collections::HashMap, path::Path};

use anyhow::{Context, Result, bail};
use conchy_winrun::runner::ConfirmationAction;
use zbus::{
    blocking::Connection,
    zvariant::{ObjectPath, OwnedValue, Value},
};

type Results = HashMap<String, OwnedValue>;

pub fn prompt(target: &Path) -> Result<ConfirmationAction> {
    let russian = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty())
        .is_some_and(|lang| lang.split(['_', '.', '@']).next() == Some("ru"));
    let (title, warning, remember, run, cancel) = if russian {
        (
            "Запустить программу для Windows?",
            "Программа получит доступ к вашим файлам. Запускайте её, только если доверяете источнику.",
            "Больше не спрашивать для этого файла",
            "Запустить",
            "Отмена",
        )
    } else {
        (
            "Run this Windows program?",
            "The program can access your files. Only run it if you trust the source.",
            "Remember my choice for this file",
            "Run",
            "Cancel",
        )
    };
    let choices = vec![("trust", remember, Vec::<(&str, &str)>::new(), "false")];
    let options = HashMap::from([
        ("grant_label", Value::from(run)),
        ("deny_label", Value::from(cancel)),
        ("choices", Value::from(choices)),
    ]);
    let handle = ObjectPath::try_from(format!(
        "/org/freedesktop/portal/desktop/request/winrun/p{}",
        std::process::id()
    ))?;
    let conn = Connection::session()?;
    let reply = conn
        .call_method(
            Some("org.freedesktop.impl.portal.desktop.conchy"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.impl.portal.Access"),
            "AccessDialog",
            &(
                handle,
                "conchy-winrun",
                "",
                title,
                target.display().to_string(),
                warning,
                options,
            ),
        )
        .context("could not show the Windows program confirmation dialog")?;
    let (code, results): (u32, Results) = reply.body().deserialize()?;
    decision(code, results)
}

fn decision(code: u32, mut results: Results) -> Result<ConfirmationAction> {
    match code {
        0 => {
            let choices = results
                .remove("choices")
                .map(Vec::<(String, String)>::try_from)
                .transpose()?
                .unwrap_or_default();
            if choices
                .iter()
                .any(|(key, value)| key == "trust" && value == "true")
            {
                Ok(ConfirmationAction::TrustAndRun)
            } else {
                Ok(ConfirmationAction::RunOnce)
            }
        }
        1 => Ok(ConfirmationAction::Cancel),
        _ => bail!("Conchy could not display the confirmation dialog"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_grant_can_run_or_remember_a_file() {
        let checked = || {
            let choices = Value::from(vec![("trust", "true")]);
            Results::from([("choices".into(), choices.try_into().unwrap())])
        };
        assert_eq!(
            decision(0, checked()).unwrap(),
            ConfirmationAction::TrustAndRun
        );
        assert_eq!(
            decision(0, Results::new()).unwrap(),
            ConfirmationAction::RunOnce
        );
        assert_eq!(decision(1, checked()).unwrap(), ConfirmationAction::Cancel);
        assert!(decision(2, checked()).is_err());
    }
}
