//! `paddock app backend NAME [seatbelt|macvm|auto]`: the route of an app on
//! macOS, chosen by the user and saved as `[apps.NAME] backend`. Without a
//! route it shows the routes. `auto` removes the choice, so paddock picks
//! the route from the bundle again (app/macroute.rs).

use anyhow::{bail, Result};
use paddock::app::{self, MacRoute, Routes};
use paddock::env::HostEnv;

/// The text lines of the routes of an app.
pub(crate) fn lines(name: &str, r: &Routes) -> Vec<String> {
    let mut out = vec![format!(
        "{name}: the next start uses {}{}",
        r.backend,
        if r.backend_saved {
            " (your choice)"
        } else {
            " (the default)"
        }
    )];
    for i in &r.routes {
        let mut l = format!(
            "  {:<9} {}",
            i.backend,
            if i.available {
                "available"
            } else {
                "not available"
            }
        );
        if i.default {
            l.push_str(", default");
        }
        if let Some(why) = &i.reason {
            l.push_str(&format!(": {why}"));
        }
        if let Some(issue) = &i.issue {
            l.push_str(&format!(" ({issue})"));
        }
        out.push(l);
    }
    out
}

/// Whether the user can save `route` for an app with these routes.
pub(crate) fn check_choice(name: &str, route: &str, r: &Routes) -> Result<Option<MacRoute>> {
    if route == "auto" {
        return Ok(None);
    }
    let Some(m) = MacRoute::parse(route) else {
        bail!("{route} is not a route of a macOS app: write seatbelt, macvm or auto");
    };
    let info = r
        .routes
        .iter()
        .find(|i| i.backend == m.backend())
        .expect("both routes are listed");
    if !info.available {
        let mut e = format!(
            "{name} cannot use the {route} route: {}",
            info.reason.as_deref().unwrap_or("it is not available")
        );
        if let Some(i) = &info.issue {
            e.push_str(&format!(" ({i})"));
        }
        bail!(e);
    }
    Ok(Some(m))
}

pub(crate) fn cmd(env: &HostEnv, name: &str, route: Option<&str>, json: bool) -> Result<i32> {
    let cfg = app::app_cfg(env, name);
    if app::mac_profile(env, name, cfg.as_ref()).is_err() {
        bail!("unknown app '{name}'. See paddock app list");
    }
    if let Some(route) = route {
        // The routes without the old choice: a new choice replaces it.
        let (label, mut facts) = app::facts_on_this_mac(env, name);
        facts.saved = None;
        let chosen = check_choice(name, route, &app::routes(&label, &facts))?;
        super::app_add::edit_app(
            env,
            name,
            &[("backend", chosen.map(|m| m.backend().to_string()))],
        )?;
    }
    let r = app::routes_on_this_mac(env, name);
    if json {
        let mut v = serde_json::to_value(&r)?;
        v["v"] = 1.into();
        v["name"] = name.into();
        println!("{}", serde_json::to_string(&v)?);
    } else {
        for l in lines(name, &r) {
            println!("{l}");
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chatgpt() -> Routes {
        let p = paddock::profile::builtin("chatgpt-desktop").unwrap();
        let mac = p.app.unwrap().macos.unwrap();
        app::routes(
            "ChatGPT",
            &app::RouteFacts {
                profile: true,
                locks: mac.unavailable,
                ..Default::default()
            },
        )
    }

    #[test]
    fn a_locked_route_cannot_be_chosen() {
        let r = chatgpt();
        let e = check_choice("chatgpt-desktop", "macvm", &r)
            .unwrap_err()
            .to_string();
        assert!(e.contains("DeviceCheck"), "{e}");
        assert!(
            e.contains("https://github.com/openai/codex/issues/56551"),
            "{e}"
        );
        assert_eq!(
            check_choice("chatgpt-desktop", "seatbelt", &r).unwrap(),
            Some(MacRoute::Seatbelt)
        );
        assert_eq!(check_choice("chatgpt-desktop", "auto", &r).unwrap(), None);
        assert!(check_choice("chatgpt-desktop", "bwrap", &r).is_err());
    }

    #[test]
    fn the_lines_name_each_route() {
        let l = lines("chatgpt-desktop", &chatgpt());
        assert_eq!(
            l[0],
            "chatgpt-desktop: the next start uses seatbelt (the default)"
        );
        assert!(l[1].contains("seatbelt") && l[1].contains("available, default"));
        assert!(l[2].contains("macvm") && l[2].contains("not available: ChatGPT waits"));
    }
}
