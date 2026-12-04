//! Roteiros de automação para testes de ponta a ponta (`--script arquivo`).
//!
//! Formato: um passo por linha; `#` inicia comentário. Coordenadas em
//! pixels CSS da janela (independentes da densidade da tela).
//!
//! ```text
//! wait 2.5
//! navigate exemplo.com
//! navigate @/tests/pages/x.html   # arquivo relativo ao diretório atual
//! click 640 120
//! move 300 200
//! command {"cmd":"new-tab"}
//! screenshot saida.png
//! quit
//! ```

use std::path::PathBuf;

use arara_core::Command;

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Wait(f64),
    Navigate(String),
    Click { x: f64, y: f64 },
    Move { x: f64, y: f64 },
    Command(Command),
    Screenshot(PathBuf),
    Quit,
}

pub fn parse(text: &str) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.split_once('#').map_or(raw, |(code, _)| code).trim();
        if line.is_empty() {
            continue;
        }
        let (verb, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        let err = |msg: &str| format!("linha {}: {msg}: {raw:?}", n + 1);
        let xy = || -> Result<(f64, f64), String> {
            let mut it = rest.split_whitespace().map(str::parse::<f64>);
            match (it.next(), it.next()) {
                (Some(Ok(x)), Some(Ok(y))) => Ok((x, y)),
                _ => Err(err("esperava duas coordenadas")),
            }
        };
        let step = match verb {
            "wait" => Step::Wait(rest.parse().map_err(|_| err("esperava segundos"))?),
            "navigate" if !rest.is_empty() => Step::Navigate(rest.to_owned()),
            "click" => {
                let (x, y) = xy()?;
                Step::Click { x, y }
            },
            "move" => {
                let (x, y) = xy()?;
                Step::Move { x, y }
            },
            "command" => Step::Command(serde_json::from_str(rest).map_err(|e| err(&e.to_string()))?),
            "screenshot" if !rest.is_empty() => Step::Screenshot(PathBuf::from(rest)),
            "quit" => Step::Quit,
            _ => return Err(err("passo desconhecido")),
        };
        steps.push(step);
    }
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_steps() {
        let steps = parse(
            "# roteiro\nwait 1.5\nnavigate exemplo.com\nclick 10 20 # botão\nmove 1 2\n\
             command {\"cmd\":\"new-tab\"}\nscreenshot a.png\nquit\n",
        )
        .unwrap();
        assert_eq!(
            steps,
            vec![
                Step::Wait(1.5),
                Step::Navigate("exemplo.com".into()),
                Step::Click { x: 10.0, y: 20.0 },
                Step::Move { x: 1.0, y: 2.0 },
                Step::Command(Command::NewTab),
                Step::Screenshot("a.png".into()),
                Step::Quit,
            ]
        );
    }

    #[test]
    fn reports_line_numbers() {
        let e = parse("wait 1\nclick 3\n").unwrap_err();
        assert!(e.starts_with("linha 2"), "{e}");
        assert!(parse("voar 1 2").is_err());
    }
}
