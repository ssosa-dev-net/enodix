//! The user's preferences (theme, terminal font, scrollback, copy and
//! paste): kept per user in the data folder, across restarts.

use std::collections::BTreeMap;
use std::fs;
use std::time::Duration;

use enodix_core::preferences::{
    normalize_chord, reserved_key, Bell, ColorScheme, DarkTheme, FontZoom, LightTheme, Preferences,
    SideView, Theme, DEFAULT_FONT_SIZE, DEFAULT_LEFT_PANEL_WIDTH, MAX_FONT_SIZE, MAX_PANEL_WIDTH,
    MAX_SCROLLBACK, MIN_FONT_SIZE, MIN_PANEL_WIDTH, RESERVED_KEYS,
};
use enodix_core::session::{join_arguments, split_arguments, JumpSharing, OwnShell};
use tempfile::TempDir;

#[test]
fn a_first_launch_follows_the_system_theme_with_the_default_terminal() {
    let data = TempDir::new().unwrap();

    let preferences = Preferences::load(data.path());

    assert_eq!(preferences, Preferences::default());
    assert_eq!(preferences.theme, Theme::System);
    assert_eq!(preferences.font_family, "Cascadia Mono");
    assert_eq!(preferences.font_size, DEFAULT_FONT_SIZE);
    assert_eq!(preferences.scrollback, 10_000);
    assert!(!preferences.copy_on_select);
    assert!(!preferences.right_click_paste);
    assert!(preferences.highlighting);
}

#[test]
fn preferences_are_remembered_across_restarts() {
    let data = TempDir::new().unwrap();
    let chosen = Preferences {
        theme: Theme::Light,
        font_family: "JetBrains Mono".into(),
        font_size: 17,
        scrollback: 50_000,
        copy_on_select: true,
        right_click_paste: true,
        highlighting: false,
        confirm_multi_line_paste: false,
        confirm_line_break_paste: true,
        check_for_updates: false,
        reconnect_restored_tabs: true,
        bell: Bell::Sound,
        ..Preferences::default()
    };

    chosen.save(data.path()).unwrap();

    assert_eq!(Preferences::load(data.path()), chosen);
}

#[test]
fn the_file_is_readable_yaml_in_the_data_folder() {
    let data = TempDir::new().unwrap();
    let folder = data.path().join("not/yet/there");
    Preferences {
        theme: Theme::Dark,
        ..Preferences::default()
    }
    .save(&folder)
    .unwrap();

    let text = fs::read_to_string(folder.join("preferences.yaml")).unwrap();
    assert!(text.contains("theme: dark"), "{text}");
    assert!(text.contains("font_size: 14"), "{text}");
    assert!(text.contains("copy_on_select: false"), "{text}");
    assert!(text.contains("highlighting: true"), "{text}");
}

#[test]
fn highlighting_can_be_turned_off_for_every_terminal() {
    let data = TempDir::new().unwrap();
    fs::write(
        data.path().join("preferences.yaml"),
        "highlighting: false
",
    )
    .unwrap();
    assert!(!Preferences::load(data.path()).highlighting);

    // A value that is not a switch keeps highlighting on.
    fs::write(
        data.path().join("preferences.yaml"),
        "highlighting: maybe
",
    )
    .unwrap();
    assert!(Preferences::load(data.path()).highlighting);
}

#[test]
fn a_hand_edited_file_keeps_its_good_values_and_drops_the_bad_ones() {
    let data = TempDir::new().unwrap();
    fs::write(
        data.path().join("preferences.yaml"),
        "theme: purple\nfont_family: Consolas\nfont_size: huge\nscrollback: 2000\ncopy_on_select: true\nunknown: 1\n",
    )
    .unwrap();

    let preferences = Preferences::load(data.path());

    assert_eq!(
        preferences,
        Preferences {
            font_family: "Consolas".into(),
            scrollback: 2000,
            copy_on_select: true,
            ..Preferences::default()
        }
    );
}

#[test]
fn an_unreadable_file_gives_the_defaults() {
    let data = TempDir::new().unwrap();
    fs::write(data.path().join("preferences.yaml"), "theme: [").unwrap();

    assert_eq!(Preferences::load(data.path()), Preferences::default());
}

#[test]
fn saving_over_a_damaged_file_keeps_every_copy_aside() {
    let data = TempDir::new().unwrap();
    let file = data.path().join("preferences.yaml");
    let damaged: [&[u8]; 2] = [b"font_size: 15\ntheme: [", b"font_family: Fira\xff\n"];
    for text in damaged {
        fs::write(&file, text).unwrap();
        assert_eq!(Preferences::load(data.path()), Preferences::default());
        Preferences::default().save(data.path()).unwrap();
    }

    let mut kept: Vec<Vec<u8>> = fs::read_dir(data.path())
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("preferences.yaml.damaged-")
        })
        .map(|entry| fs::read(entry.path()).unwrap())
        .collect();
    kept.sort();
    assert_eq!(kept, [damaged[1], damaged[0]]);
}

/// A file that is there but cannot be read (here a link to itself) is not
/// taken for no file.
#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_read_now_is_not_replaced() {
    let data = TempDir::new().unwrap();
    let file = data.path().join("preferences.yaml");
    std::os::unix::fs::symlink(&file, &file).unwrap();

    assert_eq!(Preferences::load(data.path()), Preferences::default());
    let error = Preferences::try_load(data.path()).unwrap_err();
    assert!(error.to_string().contains("preferences.yaml"), "{error}");
    let error = Preferences::default().save(data.path()).unwrap_err();

    assert!(error.to_string().contains("preferences.yaml"), "{error}");
    assert!(fs::symlink_metadata(&file).unwrap().is_symlink());
    assert_eq!(fs::read_dir(data.path()).unwrap().count(), 1);
}

#[test]
fn out_of_range_values_are_brought_into_range() {
    let preferences = Preferences {
        font_family: "   ".into(),
        font_size: 200,
        scrollback: 10_000_000,
        ..Preferences::default()
    }
    .normalized();

    assert_eq!(preferences.font_family, "Cascadia Mono");
    assert_eq!(preferences.font_size, MAX_FONT_SIZE);
    assert_eq!(preferences.scrollback, MAX_SCROLLBACK);
    let tiny = Preferences {
        font_family: "  Fira Code ".into(),
        font_size: 1,
        ..Preferences::default()
    }
    .normalized();
    assert_eq!(tiny.font_family, "Fira Code");
    assert_eq!(tiny.font_size, MIN_FONT_SIZE);
}

#[test]
fn out_of_range_values_in_the_file_are_brought_into_range() {
    let data = TempDir::new().unwrap();
    fs::write(
        data.path().join("preferences.yaml"),
        "font_size: 3\nscrollback: 99999999\n",
    )
    .unwrap();

    let preferences = Preferences::load(data.path());

    assert_eq!(preferences.font_size, MIN_FONT_SIZE);
    assert_eq!(preferences.scrollback, MAX_SCROLLBACK);

    fs::write(
        data.path().join("preferences.yaml"),
        "font_size: 70000\nscrollback: 99999999999\n",
    )
    .unwrap();
    let preferences = Preferences::load(data.path());
    assert_eq!(preferences.font_size, MAX_FONT_SIZE);
    assert_eq!(preferences.scrollback, MAX_SCROLLBACK);
}

#[test]
fn saving_stores_the_normalized_values() {
    let data = TempDir::new().unwrap();
    Preferences {
        font_size: 99,
        ..Preferences::default()
    }
    .save(data.path())
    .unwrap();

    assert_eq!(Preferences::load(data.path()).font_size, MAX_FONT_SIZE);
}

#[test]
fn zooming_steps_the_font_size_within_its_range() {
    let mut preferences = Preferences::default();

    preferences.zoom(FontZoom::In);
    assert_eq!(preferences.font_size, DEFAULT_FONT_SIZE + 1);
    preferences.zoom(FontZoom::Out);
    preferences.zoom(FontZoom::Out);
    assert_eq!(preferences.font_size, DEFAULT_FONT_SIZE - 1);
    preferences.zoom(FontZoom::Reset);
    assert_eq!(preferences.font_size, DEFAULT_FONT_SIZE);

    preferences.font_size = MAX_FONT_SIZE;
    preferences.zoom(FontZoom::In);
    assert_eq!(preferences.font_size, MAX_FONT_SIZE);
    preferences.font_size = MIN_FONT_SIZE;
    preferences.zoom(FontZoom::Out);
    assert_eq!(preferences.font_size, MIN_FONT_SIZE);
}

#[test]
fn the_interface_sees_camel_case_names() {
    let json = serde_json::to_value(Preferences::default()).unwrap();

    assert_eq!(json["theme"], "system");
    assert_eq!(json["fontFamily"], "Cascadia Mono");
    assert_eq!(json["rightClickPaste"], false);
    let back: Preferences = serde_json::from_value(json).unwrap();
    assert_eq!(back, Preferences::default());
}

#[test]
fn the_side_view_starts_at_its_default_width_and_shown() {
    let preferences = Preferences::default();
    assert_eq!(preferences.left_panel_width, DEFAULT_LEFT_PANEL_WIDTH);
    assert!(!preferences.left_panel_hidden);
}

#[test]
fn the_button_bar_starts_shown_and_its_folding_is_remembered() {
    let data = TempDir::new().unwrap();
    assert!(!Preferences::default().button_bar_hidden);
    let chosen = Preferences {
        button_bar_hidden: true,
        ..Preferences::default()
    };

    chosen.save(data.path()).unwrap();

    assert!(Preferences::load(data.path()).button_bar_hidden);
}

#[test]
fn the_side_view_width_and_folding_are_remembered_across_restarts() {
    let data = TempDir::new().unwrap();
    let chosen = Preferences {
        left_panel_width: 420,
        left_panel_hidden: true,
        ..Preferences::default()
    };

    chosen.save(data.path()).unwrap();

    assert_eq!(Preferences::load(data.path()), chosen);
}

#[test]
fn the_side_view_width_is_kept_within_its_range() {
    let narrow = Preferences {
        left_panel_width: 10,
        ..Preferences::default()
    }
    .normalized();
    assert_eq!(narrow.left_panel_width, MIN_PANEL_WIDTH);

    let wide = Preferences {
        left_panel_width: 5000,
        ..Preferences::default()
    }
    .normalized();
    assert_eq!(wide.left_panel_width, MAX_PANEL_WIDTH);

    let data = TempDir::new().unwrap();
    fs::write(
        data.path().join("preferences.yaml"),
        "left_panel_width: 99999999999\nleft_panel_hidden: maybe\n",
    )
    .unwrap();
    let loaded = Preferences::load(data.path());
    assert_eq!(loaded.left_panel_width, MAX_PANEL_WIDTH);
    assert!(!loaded.left_panel_hidden);
}

#[test]
fn the_side_view_starts_on_hosts() {
    let data = TempDir::new().unwrap();

    assert_eq!(Preferences::load(data.path()).side_view, SideView::Hosts);
}

#[test]
fn the_side_view_its_width_and_folding_are_remembered_across_restarts() {
    let data = TempDir::new().unwrap();
    let chosen = Preferences {
        side_view: SideView::Jobs,
        left_panel_width: 360,
        left_panel_hidden: true,
        ..Preferences::default()
    };

    chosen.save(data.path()).unwrap();

    let text = fs::read_to_string(data.path().join("preferences.yaml")).unwrap();
    assert!(text.contains("side_view: jobs"), "{text}");
    assert_eq!(Preferences::load(data.path()), chosen);
    for view in [
        SideView::Hosts,
        SideView::Snippets,
        SideView::Jobs,
        SideView::Backups,
        SideView::Credentials,
    ] {
        let chosen = Preferences {
            side_view: view,
            ..Preferences::default()
        };
        chosen.save(data.path()).unwrap();
        assert_eq!(Preferences::load(data.path()).side_view, view);
    }
}

#[test]
fn a_preferences_file_from_before_the_side_views_keeps_its_values() {
    let data = TempDir::new().unwrap();
    fs::write(
        data.path().join("preferences.yaml"),
        "theme: dark\nfont_size: 16\nleft_panel_width: 333\nright_panel_width: 250\nleft_panel_hidden: true\nright_panel_hidden: true\n",
    )
    .unwrap();

    let loaded = Preferences::load(data.path());

    assert_eq!(loaded.side_view, SideView::Hosts);
    assert_eq!(loaded.theme, Theme::Dark);
    assert_eq!(loaded.font_size, 16);
    assert_eq!(loaded.left_panel_width, 333);
    assert!(loaded.left_panel_hidden);
}

#[test]
fn an_unknown_side_view_falls_back_to_hosts() {
    let data = TempDir::new().unwrap();
    fs::write(
        data.path().join("preferences.yaml"),
        "side_view: dashboards\nfont_size: 15\n",
    )
    .unwrap();

    let loaded = Preferences::load(data.path());

    assert_eq!(loaded.side_view, SideView::Hosts);
    assert_eq!(loaded.font_size, 15);
}

#[test]
fn the_interface_sees_the_side_view_by_name() {
    let json = serde_json::to_value(Preferences {
        side_view: SideView::Backups,
        ..Preferences::default()
    })
    .unwrap();

    assert_eq!(json["sideView"], "backups");
}

#[test]
fn an_old_file_with_right_panel_values_loads_and_ignores_them() {
    let data = TempDir::new().unwrap();
    fs::write(
        data.path().join("preferences.yaml"),
        "font_size: 17\nleft_panel_width: 345\nright_panel_width: 420\nleft_panel_hidden: false\nright_panel_hidden: true\n",
    )
    .unwrap();

    let loaded = Preferences::load(data.path());

    assert_eq!(loaded.font_size, 17);
    assert_eq!(loaded.left_panel_width, 345);
    assert!(!loaded.left_panel_hidden);
    let json = serde_json::to_value(&loaded).unwrap();
    assert!(json.get("rightPanelWidth").is_none(), "{json}");
    assert!(json.get("rightPanelHidden").is_none(), "{json}");

    loaded.save(data.path()).unwrap();
    let text = fs::read_to_string(data.path().join("preferences.yaml")).unwrap();
    assert!(!text.contains("right_panel"), "{text}");
    assert_eq!(Preferences::load(data.path()), loaded);
}

#[test]
fn the_interface_ignores_right_panel_values_it_sends() {
    let mut json = serde_json::to_value(Preferences::default()).unwrap();
    json["rightPanelWidth"] = 500.into();
    json["rightPanelHidden"] = true.into();

    let back: Preferences = serde_json::from_value(json).unwrap();

    assert_eq!(back, Preferences::default());
}

#[test]
fn a_file_written_by_0_2_0_carries_every_choice_over() {
    // Every key 0.2.0 wrote, none at its default (the redesign, #61, must
    // keep them all but the right panel's, which it retired).
    let data = TempDir::new().unwrap();
    fs::write(
        data.path().join("preferences.yaml"),
        "theme: light
font_family: JetBrains Mono
font_size: 18
scrollback: 2500
copy_on_select: true
right_click_paste: true
highlighting: false
confirm_multi_line_paste: false
check_for_updates: false
left_panel_width: 512
right_panel_width: 300
left_panel_hidden: true
button_bar_hidden: true
right_panel_hidden: true
",
    )
    .unwrap();

    let loaded = Preferences::load(data.path());

    assert_eq!(
        loaded,
        Preferences {
            theme: Theme::Light,
            dark_theme: DarkTheme::Graphite,
            light_theme: LightTheme::Daylight,
            font_family: "JetBrains Mono".into(),
            font_size: 18,
            line_height: 100,
            cursor_blink: true,
            always_frame_production: false,
            interface_size: 100,
            rail_names: true,
            scrollback: 2500,
            copy_on_select: true,
            right_click_paste: true,
            highlighting: false,
            confirm_multi_line_paste: false,
            confirm_line_break_paste: false,
            guard_outside_production: true,
            check_for_updates: false,
            vault_lock_minutes: 0,
            // A file written before #96's second part locks with the
            // computer: the default.
            vault_lock_with_computer: true,
            // And one written before #125 shares jump hosts.
            share_jump_hosts: true,
            jump_host_grace_minutes: 5,
            reconnect_restored_tabs: false,
            bell: Bell::Mark,
            left_panel_width: 512,
            left_panel_hidden: true,
            button_bar_hidden: true,
            side_view: SideView::Hosts,
            local_shell: String::new(),
            own_shells: Vec::new(),
            config_git_repository: String::new(),
            config_git_repositories: BTreeMap::new(),
            secret_manager_programs: BTreeMap::new(),
            log_folder: String::new(),
            log_file_name: String::new(),
            log_copy_folder: String::new(),
            log_syslog: String::new(),
            config_git_mask_secrets: true,
            config_export_mask_secrets: false,
            run_keep_days: 0,
            neighbour_refresh_hours: 0,
            color_scheme: ColorScheme::Default,
            custom_colors: BTreeMap::new(),
            shortcuts: BTreeMap::new(),
            snippet_keys: BTreeMap::new(),
            keymap: BTreeMap::new(),
            keymap_resolved: BTreeMap::new(),
        }
    );
}

/// Connections to jump hosts are shared for five minutes as it starts; the
/// choice is kept, an hour at most (#125).
#[test]
fn how_jump_hosts_are_shared_is_remembered() {
    let data = TempDir::new().unwrap();
    let minutes = |minutes: u64| Duration::from_secs(minutes * 60);
    let start = Preferences::load(data.path()).jump_sharing();
    assert_eq!(start, JumpSharing::default());
    assert!(start.enabled);
    assert_eq!(start.grace, minutes(5));
    assert_eq!(start.longest, minutes(12 * 60));

    for (share, kept, enabled, grace) in [
        (true, 0, true, minutes(0)),
        (true, 30, true, minutes(30)),
        (true, 1000, true, minutes(60)),
        (false, 30, false, minutes(0)),
    ] {
        Preferences {
            share_jump_hosts: share,
            jump_host_grace_minutes: kept,
            ..Preferences::default()
        }
        .save(data.path())
        .unwrap();
        let sharing = Preferences::load(data.path()).jump_sharing();
        assert_eq!((sharing.enabled, sharing.grace), (enabled, grace));
        assert_eq!(sharing.longest, start.longest);
    }
    assert_eq!(Preferences::load(data.path()).jump_host_grace_minutes, 30);
}

#[test]
fn the_local_shell_is_remembered_and_defaults_to_the_computers_first() {
    let data = TempDir::new().unwrap();
    assert_eq!(Preferences::default().local_shell, "");

    let chosen = Preferences {
        local_shell: "  wsl:Ubuntu ".into(),
        ..Preferences::default()
    };
    chosen.save(data.path()).unwrap();

    assert_eq!(Preferences::load(data.path()).local_shell, "wsl:Ubuntu");
}

fn own_shell(name: &str, program: &str, args: &[&str]) -> OwnShell {
    OwnShell {
        name: name.into(),
        program: program.into(),
        args: args.iter().map(|arg| (*arg).into()).collect(),
    }
}

#[test]
fn own_shells_are_remembered_with_their_arguments_as_a_list() {
    let data = TempDir::new().unwrap();
    assert!(Preferences::default().own_shells.is_empty());

    let mut chosen = Preferences::default();
    let args = ["-c", "say \"it's\" $HOME", "", "C:\\My files\\"];
    chosen
        .put_own_shell(own_shell("Nushell", "nu", &args), None)
        .unwrap();
    chosen.local_shell = "own:Nushell".into();
    chosen.save(data.path()).unwrap();

    let loaded = Preferences::load(data.path());
    assert_eq!(loaded.own_shells, [own_shell("Nushell", "nu", &args)]);
    assert_eq!(loaded.local_shell, "own:Nushell");
}

#[test]
fn the_arguments_of_an_own_shell_are_split_at_spaces_outside_quotes() {
    let split = |line: &str| split_arguments(line).unwrap();
    assert!(split("  ").is_empty());
    assert_eq!(split("  --login \t -i "), ["--login", "-i"]);
    // Quotes keep spaces; a backslash is only a backslash.
    assert_eq!(
        split(r#"-d "C:\My files\" 'say "hi"' --at="a b"c """#),
        ["-d", r"C:\My files\", "say \"hi\"", "--at=a bc", ""]
    );
    // Nothing a shell would do is done.
    assert_eq!(
        split("$HOME %PATH% ~ * a;b"),
        ["$HOME", "%PATH%", "~", "*", "a;b"]
    );
    assert!(split_arguments("-c \"never closed")
        .unwrap_err()
        .contains("not closed"));
    assert!(split_arguments("it's").is_err());
    assert!(split_arguments("a\nb").is_err());
}

#[test]
fn arguments_are_shown_as_they_would_be_typed() {
    for args in [
        &["--login", "-i"][..],
        &["", "two words", r"C:\My files\", r"C:\plain\"],
        &[
            "it's",
            "say \"hi\"",
            "it's \"both\"",
            "\"",
            "\"\"'",
            "'\" \"'",
        ],
        &[],
    ] {
        let args: Vec<String> = args.iter().map(|arg| (*arg).into()).collect();
        let line = join_arguments(&args);
        assert_eq!(split_arguments(&line).unwrap(), args, "{line}");
    }
    assert_eq!(join_arguments(&["-d".into(), "a b".into()]), "-d \"a b\"");
}

#[test]
fn an_own_shell_typed_in_a_form_is_tidied_and_named() {
    let typed = OwnShell::typed(" ", " \"C:\\Tools\\nu.exe\" ", "-l").unwrap();
    assert_eq!(typed, own_shell("nu", "C:\\Tools\\nu.exe", &["-l"]));
    assert_eq!(typed.id(), "own:nu");
    assert_eq!(
        OwnShell::typed("REPL", "python3.12", "").unwrap(),
        own_shell("REPL", "python3.12", &[])
    );
    assert_eq!(
        OwnShell::typed("", "python3.12", "").unwrap().name,
        "python3.12"
    );
    assert!(OwnShell::typed("x", " \"\" ", "").is_err());
    assert!(OwnShell::typed("x", "a\nb", "").is_err());
}

/// An older version reads each key it knows on its own and has no
/// `own_shells`: what it does know must keep the form it had.
#[test]
fn own_shells_leave_the_rest_of_the_file_as_older_versions_read_it() {
    let data = TempDir::new().unwrap();
    let file = data.path().join("preferences.yaml");
    let plain = Preferences {
        font_size: 18,
        ..Preferences::default()
    };
    plain.save(data.path()).unwrap();
    let before = fs::read_to_string(&file).unwrap();
    assert!(!before.contains("own_shells"), "{before}");

    let mut chosen = plain;
    chosen
        .put_own_shell(own_shell("Nushell", "nu", &["-l"]), None)
        .unwrap();
    chosen.save(data.path()).unwrap();
    let after = fs::read_to_string(&file).unwrap();
    let mut mapping: serde_norway::Mapping = serde_norway::from_str(&after).unwrap();
    assert!(mapping.remove("own_shells").is_some(), "{after}");
    assert_eq!(
        mapping,
        serde_norway::from_str::<serde_norway::Mapping>(&before).unwrap()
    );
}

/// What `own_shells` holds in the file, as it is written.
fn own_shells_in_file(data: &TempDir) -> Vec<serde_norway::Value> {
    let text = fs::read_to_string(data.path().join("preferences.yaml")).unwrap();
    let file: serde_norway::Value = serde_norway::from_str(&text).unwrap();
    file["own_shells"]
        .as_sequence()
        .cloned()
        .unwrap_or_default()
}

#[test]
fn plain_numbers_and_switches_among_the_arguments_are_their_text() {
    let data = TempDir::new().unwrap();
    fs::write(
        data.path().join("preferences.yaml"),
        "local_shell: own:Lab
own_shells:
  - {name: Lab, program: ssh, args: [-p, 22, -1, true, no]}
",
    )
    .unwrap();

    let loaded = Preferences::load(data.path());

    let args = ["-p", "22", "-1", "true", "no"];
    assert_eq!(loaded.own_shells, [own_shell("Lab", "ssh", &args)]);
    assert_eq!(loaded.local_shell, "own:Lab");
}

#[test]
fn an_own_shell_that_cannot_be_read_stays_in_the_file() {
    let data = TempDir::new().unwrap();
    let file = data.path().join("preferences.yaml");
    fs::write(
        &file,
        "own_shells:
  - {name: Slip, program: two, args: [--rate, 1.10], note: mine}
  - {name: One, program: one}
  - just text
",
    )
    .unwrap();
    let written = own_shells_in_file(&data);

    let mut loaded = Preferences::load(data.path());
    assert_eq!(loaded.own_shells, [own_shell("One", "one", &[])]);
    loaded.font_size = 18;
    loaded.save(data.path()).unwrap();
    loaded.remove_own_shell("One");
    loaded.save(data.path()).unwrap();
    // Twice: each is there once.
    loaded.save(data.path()).unwrap();

    assert_eq!(
        own_shells_in_file(&data),
        [written[0].clone(), written[2].clone()]
    );
    assert_eq!(Preferences::load(data.path()).font_size, 18);

    // Put right by hand, it is a shell like any other.
    let text = fs::read_to_string(&file).unwrap();
    fs::write(&file, text.replace("1.1", "'1.10'")).unwrap();
    assert_eq!(
        Preferences::load(data.path()).own_shells,
        [own_shell("Slip", "two", &["--rate", "1.10"])]
    );
}

#[test]
fn a_slip_in_one_own_shell_costs_only_that_one() {
    let data = TempDir::new().unwrap();
    fs::write(
        data.path().join("preferences.yaml"),
        "font_size: 18
local_shell: own:Gone
own_shells:
  - {name: One, program: one}
  - {name: Bad argument, program: two, args: [-p, [22]]}
  - {name: No program}
  - just text
  - {name: ' one ', program: ' \"C:\\Some where\\three.exe\" ', args: [x]}
  - {program: /opt/four.exe}
",
    )
    .unwrap();

    let loaded = Preferences::load(data.path());

    assert_eq!(
        loaded.own_shells,
        [
            own_shell("One", "one", &[]),
            own_shell("one (2)", "C:\\Some where\\three.exe", &["x"]),
            own_shell("four", "/opt/four.exe", &[]),
        ]
    );
    // The default is never one that is not there.
    assert_eq!(loaded.local_shell, "");
    assert_eq!(loaded.font_size, 18);

    fs::write(
        data.path().join("preferences.yaml"),
        "font_size: 18\nown_shells: bash\n",
    )
    .unwrap();
    let loaded = Preferences::load(data.path());
    assert!(loaded.own_shells.is_empty());
    assert_eq!(loaded.font_size, 18);
}

#[test]
fn the_default_follows_an_own_shell_that_is_renamed_or_removed() {
    let mut chosen = Preferences::default();
    chosen
        .put_own_shell(own_shell("One", "one", &[]), None)
        .unwrap();
    chosen
        .put_own_shell(own_shell("Two", "two", &[]), None)
        .unwrap();
    chosen.local_shell = "own:One".into();

    // No two have one name, whatever the case.
    let refused = chosen.put_own_shell(own_shell("ONE", "x", &[]), None);
    assert!(refused.unwrap_err().contains("already"));
    assert!(chosen
        .put_own_shell(own_shell("two", "x", &[]), Some("One"))
        .is_err());

    chosen
        .put_own_shell(own_shell("Uno", "one", &["-x"]), Some("One"))
        .unwrap();
    assert_eq!(chosen.local_shell, "own:Uno");
    assert_eq!(
        chosen.own_shells,
        [
            own_shell("Uno", "one", &["-x"]),
            own_shell("Two", "two", &[])
        ]
    );

    chosen.remove_own_shell("Two");
    assert_eq!(chosen.local_shell, "own:Uno");
    chosen.remove_own_shell("Uno");
    assert!(chosen.own_shells.is_empty());
    assert_eq!(chosen.local_shell, "");
}

#[test]
fn the_themes_and_the_eye_settings_are_remembered() {
    let data = TempDir::new().unwrap();
    let chosen = Preferences {
        dark_theme: DarkTheme::HighContrast,
        light_theme: LightTheme::SolarizedLight,
        line_height: 125,
        cursor_blink: false,
        always_frame_production: true,
        interface_size: 125,
        rail_names: false,
        ..Preferences::default()
    };
    chosen.save(data.path()).unwrap();

    assert_eq!(Preferences::load(data.path()), chosen);
    let text = fs::read_to_string(data.path().join("preferences.yaml")).unwrap();
    assert!(text.contains("dark_theme: high-contrast"), "{text}");
    assert!(text.contains("light_theme: solarized-light"), "{text}");
}

#[test]
fn a_choice_of_a_newer_version_is_kept_for_it() {
    let data = TempDir::new().unwrap();
    fs::write(
        data.path().join("preferences.yaml"),
        "theme: dark\nfuture_choice:\n  one: 1\ncustom_colors:\n  red: '#aabbcc'\n",
    )
    .unwrap();

    // This version's own choices go when they are taken back.
    let mut loaded = Preferences::load(data.path());
    loaded.custom_colors.clear();
    loaded.save(data.path()).unwrap();

    let text = fs::read_to_string(data.path().join("preferences.yaml")).unwrap();
    assert!(text.contains("future_choice:\n  one: 1"), "{text}");
    assert!(!text.contains("custom_colors"), "{text}");
}

#[test]
fn a_theme_this_version_does_not_know_costs_only_that_choice() {
    let data = TempDir::new().unwrap();
    fs::write(
        data.path().join("preferences.yaml"),
        "theme: dark\ndark_theme: fog\nlight_theme: fog\nline_height: 900\ncolor_scheme: nord\n",
    )
    .unwrap();

    let loaded = Preferences::load(data.path());

    assert_eq!(loaded.theme, Theme::Dark);
    assert_eq!(loaded.dark_theme, DarkTheme::Graphite);
    assert_eq!(loaded.light_theme, LightTheme::Fog);
    assert_eq!(loaded.line_height, 160);
    assert_eq!(loaded.color_scheme, ColorScheme::Nord);
}

#[test]
fn the_colour_scheme_and_own_colours_are_remembered() {
    let data = TempDir::new().unwrap();
    assert_eq!(Preferences::default().color_scheme, ColorScheme::Default);
    assert!(Preferences::default().custom_colors.is_empty());

    let chosen = Preferences {
        color_scheme: ColorScheme::SolarizedDark,
        custom_colors: BTreeMap::from([("background".into(), "#102030".into())]),
        ..Preferences::default()
    };
    chosen.save(data.path()).unwrap();

    assert_eq!(Preferences::load(data.path()), chosen);
    let text = fs::read_to_string(data.path().join("preferences.yaml")).unwrap();
    assert!(text.contains("color_scheme: solarized-dark"), "{text}");
}

#[test]
fn own_colours_are_checked_one_by_one() {
    let data = TempDir::new().unwrap();
    fs::write(
        data.path().join("preferences.yaml"),
        "color_scheme: wyse60\ncustom_colors:\n  red: '#ABC'\n  bright-cyan: '#00FFAA'\n  green: lime\n  blue: 12\n  plaid: '#112233'\n",
    )
    .unwrap();

    let loaded = Preferences::load(data.path());

    assert_eq!(loaded.color_scheme, ColorScheme::Default);
    assert_eq!(
        loaded.custom_colors,
        BTreeMap::from([
            ("red".into(), "#aabbcc".into()),
            ("bright-cyan".into(), "#00ffaa".into()),
        ])
    );
}

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[test]
fn chords_are_read_in_one_written_form() {
    assert_eq!(
        normalize_chord("ctrl+shift+k").as_deref(),
        Some("Ctrl+Shift+K")
    );
    assert_eq!(
        normalize_chord("Shift + Alt + 7").as_deref(),
        Some("Alt+Shift+7")
    );
    assert_eq!(normalize_chord("Ctrl+,").as_deref(), Some("Ctrl+,"));
    assert_eq!(normalize_chord("Ctrl++").as_deref(), Some("Ctrl++"));
    assert_eq!(
        normalize_chord("ctrl+pagedown").as_deref(),
        Some("Ctrl+PageDown")
    );
    assert_eq!(normalize_chord("f5").as_deref(), Some("F5"));
    // Plain typing, shift alone, two keys, nothing, unknown names.
    for bad in [
        "K",
        "Shift+K",
        "Ctrl+K+L",
        "Ctrl",
        "",
        "Ctrl+Enter",
        "Ctrl+F99",
    ] {
        assert_eq!(normalize_chord(bad), None, "{bad}");
    }
}

#[test]
fn moved_shortcuts_and_snippet_keys_are_remembered() {
    let data = TempDir::new().unwrap();
    let chosen = Preferences {
        shortcuts: map(&[("quick-open", "Ctrl+P")]),
        snippet_keys: map(&[("Ctrl+Shift+U", "show version"), ("F5", "save")]),
        ..Preferences::default()
    };
    chosen.save(data.path()).unwrap();

    let loaded = Preferences::load(data.path());

    assert_eq!(loaded, chosen);
    let now = loaded.effective_shortcuts();
    assert_eq!(now["quick-open"], "Ctrl+P");
    assert_eq!(now["close-tab"], "Ctrl+Shift+W");
    // The command window (#119) has a key of its own, and can be moved.
    assert_eq!(now["command-window"], "Ctrl+Shift+Y");
}

#[test]
fn bad_or_clashing_keys_are_dropped_one_by_one() {
    let data = TempDir::new().unwrap();
    fs::write(
        data.path().join("preferences.yaml"),
        "shortcuts:\n  quick-open: ctrl+p\n  close-tab: Ctrl+P\n  no-such-action: Ctrl+J\n  details: J\n  preferences: 5\n\
         snippet_keys:\n  ctrl+shift+w: clashes with close tab\n  ctrl+k: free, quick open moved\n  Ctrl+Q: ''\n  Q: plain\n",
    )
    .unwrap();

    let loaded = Preferences::load(data.path());

    // Close tab asked for the key quick open already has.
    assert_eq!(loaded.shortcuts, map(&[("quick-open", "Ctrl+P")]));
    assert_eq!(
        loaded.snippet_keys,
        map(&[("Ctrl+K", "free, quick open moved")])
    );
}

#[test]
fn keys_the_app_keeps_cannot_be_bound_on_read_or_write() {
    // Read: from a hand-edited file, one by one.
    let data = TempDir::new().unwrap();
    fs::write(
        data.path().join("preferences.yaml"),
        "shortcuts:\n  quick-open: ctrl+v\n  close-tab: Ctrl+Shift+Q\n  details: ctrl+tab\n\
         snippet_keys:\n  ctrl+c: copy\n  Ctrl+=: zoom\n  ctrl+shift+h: hosts\n  F5: fine\n",
    )
    .unwrap();
    let loaded = Preferences::load(data.path());
    assert_eq!(loaded.shortcuts, map(&[("close-tab", "Ctrl+Shift+Q")]));
    assert_eq!(loaded.snippet_keys, map(&[("F5", "fine")]));
    // The refused action keeps its own default key.
    assert_eq!(loaded.effective_shortcuts()["quick-open"], "Ctrl+K");

    // Write: what is saved is already without them.
    let saved = TempDir::new().unwrap();
    Preferences {
        shortcuts: map(&[("preferences", "Ctrl+Shift+V"), ("details", "Ctrl+J")]),
        snippet_keys: map(&[("Ctrl+PageUp", "tab"), ("Alt+1", "ok")]),
        ..Preferences::default()
    }
    .save(saved.path())
    .unwrap();
    let text = fs::read_to_string(saved.path().join("preferences.yaml")).unwrap();
    assert!(
        !text.contains("Ctrl+Shift+V") && !text.contains("PageUp"),
        "{text}"
    );
    let back = Preferences::load(saved.path());
    assert_eq!(back.shortcuts, map(&[("details", "Ctrl+J")]));
    assert_eq!(back.snippet_keys, map(&[("Alt+1", "ok")]));
}

#[test]
fn a_binding_on_the_scrollback_keys_is_dropped_on_read() {
    // Ctrl+Shift+A, K and X became the scrollback actions (#105): an older
    // file that bound a snippet or a shortcut there loses that binding.
    let data = TempDir::new().unwrap();
    fs::write(
        data.path().join("preferences.yaml"),
        "shortcuts:\n  details: ctrl+shift+k\n  edit-host: Ctrl+Shift+Q\n\
         snippet_keys:\n  ctrl+shift+a: all\n  Ctrl+Shift+X: cut\n  Ctrl+Shift+Y: kept\n",
    )
    .unwrap();
    let loaded = Preferences::load(data.path());
    assert_eq!(loaded.shortcuts, map(&[("edit-host", "Ctrl+Shift+Q")]));
    assert_eq!(loaded.snippet_keys, map(&[("Ctrl+Shift+Y", "kept")]));
    assert_eq!(loaded.effective_shortcuts()["details"], "Ctrl+Shift+D");
}

#[test]
fn a_users_own_binding_on_the_command_windows_key_wins_and_is_never_dropped() {
    // Ctrl+Shift+Y became the command window's default (#119). A snippet
    // key on it, or an action moved onto it, was made first: it stays
    // through a load and a save, and the command window has no key (it is
    // still in the palette).
    let data = TempDir::new().unwrap();
    fs::write(
        data.path().join("preferences.yaml"),
        "snippet_keys:
  ctrl+shift+y: kept
",
    )
    .unwrap();
    let loaded = Preferences::load(data.path());
    assert_eq!(loaded.snippet_keys, map(&[("Ctrl+Shift+Y", "kept")]));
    assert!(!loaded.effective_shortcuts().contains_key("command-window"));
    loaded.save(data.path()).unwrap();
    let again = Preferences::load(data.path());
    assert_eq!(again.snippet_keys, map(&[("Ctrl+Shift+Y", "kept")]));

    let other = TempDir::new().unwrap();
    fs::write(
        other.path().join("preferences.yaml"),
        "shortcuts:
  details: ctrl+shift+y
",
    )
    .unwrap();
    let loaded = Preferences::load(other.path());
    let now = loaded.effective_shortcuts();
    assert_eq!(now["details"], "Ctrl+Shift+Y");
    assert!(!now.contains_key("command-window"));

    // The user moving the command window itself is kept, wherever.
    let moved = TempDir::new().unwrap();
    fs::write(
        moved.path().join("preferences.yaml"),
        "shortcuts:
  command-window: ctrl+shift+u
",
    )
    .unwrap();
    let loaded = Preferences::load(moved.path());
    assert_eq!(
        loaded.effective_shortcuts()["command-window"],
        "Ctrl+Shift+U"
    );
}

#[test]
fn the_reserved_keys_are_listed_with_what_they_do() {
    assert_eq!(
        reserved_key("ctrl+c"),
        Some("copies the selection or interrupts")
    );
    assert_eq!(
        reserved_key("Ctrl+Shift+PageUp"),
        Some("moves the tab left")
    );
    assert_eq!(reserved_key("Ctrl+J"), None);
    // No default shortcut is reserved.
    for (_, default) in enodix_core::preferences::SHORTCUT_ACTIONS {
        assert_eq!(reserved_key(default), None, "{default}");
    }
    assert!(!RESERVED_KEYS.is_empty());
}

#[test]
fn the_bell_marks_the_tab_unless_the_user_chose_otherwise() {
    let data = TempDir::new().unwrap();
    assert_eq!(Preferences::load(data.path()).bell, Bell::Mark);

    for chosen in [Bell::Off, Bell::Sound, Bell::Mark] {
        Preferences {
            bell: chosen,
            ..Preferences::default()
        }
        .save(data.path())
        .unwrap();
        assert_eq!(Preferences::load(data.path()).bell, chosen);
    }

    // A value this version does not know is the default.
    fs::write(data.path().join("preferences.yaml"), "bell: whistle\n").unwrap();
    assert_eq!(Preferences::load(data.path()).bell, Bell::Mark);
}

#[test]
fn the_git_store_repository_is_off_by_default_and_remembered() {
    let data = TempDir::new().unwrap();
    assert_eq!(Preferences::load(data.path()).config_git_repository, "");

    let chosen = Preferences {
        config_git_repository: "  /srv/configs  ".into(),
        ..Preferences::default()
    };
    chosen.save(data.path()).unwrap();

    assert_eq!(
        Preferences::load(data.path()).config_git_repository,
        "/srv/configs"
    );
}

/// #531: a workspace's own repository counts before the one for all of
/// them, which an earlier version kept, and so does having none.
#[test]
fn each_workspace_has_its_own_git_store_repository() {
    let data = TempDir::new().unwrap();
    let own = |entries: &[(&str, &str)]| -> BTreeMap<String, String> {
        entries
            .iter()
            .map(|(id, folder)| (id.to_string(), folder.to_string()))
            .collect()
    };
    let of = |workspace: &str| {
        Preferences::load(data.path())
            .git_repositories()
            .of(workspace)
            .map(std::path::Path::to_path_buf)
    };
    fs::write(
        data.path().join("preferences.yaml"),
        "config_git_repository: /srv/configs\n",
    )
    .unwrap();
    assert_eq!(of("a"), Some("/srv/configs".into()));

    let chosen = Preferences {
        config_git_repositories: own(&[("a", " /srv/a "), ("b", "")]),
        ..Preferences::load(data.path())
    };
    chosen.save(data.path()).unwrap();
    assert_eq!(of("a"), Some("/srv/a".into()));
    assert_eq!(of("b"), None);
    assert_eq!(of("c"), Some("/srv/configs".into()));

    // With none for the others, an empty one says nothing.
    let chosen = Preferences {
        config_git_repositories: own(&[("a", "/srv/a"), ("b", " ")]),
        ..Preferences::default()
    };
    chosen.save(data.path()).unwrap();
    assert_eq!(
        Preferences::load(data.path()).config_git_repositories,
        own(&[("a", "/srv/a")])
    );
}

#[test]
fn the_log_folder_and_file_name_are_the_apps_own_by_default_and_remembered() {
    let data = TempDir::new().unwrap();
    let defaults = Preferences::load(data.path());
    assert_eq!(defaults.log_folder, "");
    assert_eq!(defaults.log_file_name, "");
    // Nothing is copied anywhere until the user says where (#154).
    assert_eq!(
        (&*defaults.log_copy_folder, &*defaults.log_syslog),
        ("", "")
    );

    let chosen = Preferences {
        log_folder: "  /srv/logs  ".into(),
        log_file_name: " {ticket}_{host}_{date} ".into(),
        log_copy_folder: " /mnt/logs ".into(),
        log_syslog: " tls://logs.example.com ".into(),
        ..Preferences::default()
    };
    chosen.save(data.path()).unwrap();
    let loaded = Preferences::load(data.path());
    assert_eq!(loaded.log_folder, "/srv/logs");
    assert_eq!(loaded.log_file_name, "{ticket}_{host}_{date}");
    assert_eq!(loaded.log_copy_folder, "/mnt/logs");
    assert_eq!(loaded.log_syslog, "tls://logs.example.com");

    // A template that does not parse is not kept.
    let broken = Preferences {
        log_file_name: "{nothing}".into(),
        ..Preferences::default()
    }
    .normalized();
    assert_eq!(broken.log_file_name, "");
}

#[test]
fn masking_secrets_is_on_for_the_git_store_and_off_for_copies_and_remembered() {
    let data = TempDir::new().unwrap();
    let defaults = Preferences::load(data.path());
    assert!(defaults.config_git_mask_secrets);
    assert!(!defaults.config_export_mask_secrets);

    let chosen = Preferences {
        config_git_mask_secrets: false,
        config_export_mask_secrets: true,
        ..Preferences::default()
    };
    chosen.save(data.path()).unwrap();

    let loaded = Preferences::load(data.path());
    assert!(!loaded.config_git_mask_secrets);
    assert!(loaded.config_export_mask_secrets);
}
