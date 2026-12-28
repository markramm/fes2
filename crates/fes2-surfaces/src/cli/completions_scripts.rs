//! Writes the `bash`, `zsh` and `fish` completion scripts from the clap command tree. The scripts
//! call `fes __complete` for values that depend on the KB, such as entry ids and tags.

use crate::cli::help_guides::HELP_TOPIC_NAMES;
use clap::Command;
use std::fmt::Write as _;

fn visible_subcommands(cmd: &Command) -> Vec<&Command> {
    cmd.get_subcommands()
        .filter(|sc| !sc.is_hide_set())
        .collect()
}

fn collect_flag_tokens(cmd: &Command) -> Vec<String> {
    let mut out = Vec::new();
    for arg in cmd.get_arguments() {
        if arg.is_hide_set() {
            continue;
        }
        if let Some(long) = arg.get_long() {
            out.push(format!("--{long}"));
        }
        if let Some(short) = arg.get_short() {
            out.push(format!("-{short}"));
        }
    }
    out.push("--help".to_owned());
    out.push("-h".to_owned());
    out.sort();
    out.dedup();
    out
}

fn collect_subcommand_names(cmd: &Command) -> Vec<String> {
    let mut names = Vec::new();
    for sc in visible_subcommands(cmd) {
        names.push(sc.get_name().to_owned());
        for alias in sc.get_visible_aliases() {
            names.push(alias.to_owned());
        }
    }
    if cmd.get_name() == "fes2" {
        names.push("help".to_owned());
    }
    names.sort();
    names.dedup();
    names
}

pub(crate) fn render_bash(root: &Command) -> String {
    let mut out = String::new();
    emit_bash_preamble(&mut out);
    emit_bash_dynamic_dispatch(&mut out);

    let _ = writeln!(out, "  case \"$path\" in");
    let mut cases = Vec::new();
    collect_bash_cases(root, "", &mut cases);
    for (path_key, words) in cases {
        let _ = writeln!(
            out,
            "    \"{path_key}\") COMPREPLY=( $(compgen -W \"{words}\" -- \"$cur\") ) ;;"
        );
    }
    let topics = HELP_TOPIC_NAMES.join(" ");
    let _ = writeln!(
        out,
        "    \"help\") COMPREPLY=( $(compgen -W \"topics {topics} {}\" -- \"$cur\") ) ;;",
        collect_subcommand_names(root).join(" ")
    );
    let _ = writeln!(out, "  esac");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "complete -F _fes2_completions fes2 fes");
    out
}

fn emit_bash_preamble(out: &mut String) {
    let _ = writeln!(out, "# Bash completions for fes2 / fes");
    let _ = writeln!(out, "_fes2_dynamic() {{");
    let _ = writeln!(
        out,
        "  local bin=\"$1\" kind=\"$2\" prefix=\"$3\" kb_opt=\"$4\" cwd_opt=\"$5\" val"
    );
    let _ = writeln!(out, "  local -a args=()");
    let _ = writeln!(
        out,
        "  if [[ -n \"$cwd_opt\" ]]; then args+=(\"-C\" \"$cwd_opt\"); fi"
    );
    let _ = writeln!(out, "  args+=(\"__complete\" \"$kind\")");
    let _ = writeln!(
        out,
        "  if [[ \"$kind\" != \"kbs\" && -n \"$kb_opt\" ]]; then args+=(\"-k\" \"$kb_opt\"); fi"
    );
    let _ = writeln!(out, "  args+=(\"--\" \"$prefix\")");
    let _ = writeln!(out, "  while IFS=$'\\t' read -r val _; do");
    let _ = writeln!(out, "    [[ -n \"$val\" ]] && printf '%s\\n' \"$val\"");
    let _ = writeln!(out, "  done < <(\"$bin\" \"${{args[@]}}\" 2>/dev/null)");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "_fes2_strip_colon_prefix() {{");
    let _ = writeln!(out, "  local prefix=\"$1\" idx");
    let _ = writeln!(out, "  [[ -z \"$prefix\" ]] && return 0");
    let _ = writeln!(out, "  for idx in \"${{!COMPREPLY[@]}}\"; do");
    let _ = writeln!(
        out,
        "    COMPREPLY[$idx]=\"${{COMPREPLY[$idx]#\"$prefix\"}}\""
    );
    let _ = writeln!(out, "  done");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "_fes2_completions() {{");
    let _ = writeln!(
        out,
        "  local bin=\"${{COMP_WORDS[0]}}\" cur prev path=\"\" kb_opt=\"\" cwd_opt=\"\" i word pos=0"
    );
    let _ = writeln!(out, "  COMPREPLY=()");
    let _ = writeln!(out, "  cur=\"${{COMP_WORDS[COMP_CWORD]}}\"");
    let _ = writeln!(out, "  prev=\"${{COMP_WORDS[COMP_CWORD-1]}}\"");
    let _ = writeln!(out, "  for ((i=1; i<COMP_CWORD; i++)); do");
    let _ = writeln!(out, "    word=\"${{COMP_WORDS[i]}}\"");
    let _ = writeln!(out, "    case \"$word\" in");
    let _ = writeln!(
        out,
        "      -C|--cwd) ((i+1<COMP_CWORD)) && cwd_opt=\"${{COMP_WORDS[i+1]}}\"; ((i++)); continue ;;"
    );
    let _ = writeln!(
        out,
        "      --cwd=*) cwd_opt=\"${{word#--cwd=}}\"; continue ;;"
    );
    let _ = writeln!(
        out,
        "      -k|--kb) ((i+1<COMP_CWORD)) && kb_opt=\"${{COMP_WORDS[i+1]}}\"; ((i++)); continue ;;"
    );
    let _ = writeln!(out, "      --kb=*) kb_opt=\"${{word#--kb=}}\"; continue ;;");
    let _ = writeln!(
        out,
        "      --format|-t|--type|--tag|--exclude-tag|--exclude-kb|--exclude-type) ((i++)); continue ;;"
    );
    let _ = writeln!(out, "      -*) continue ;;");
    let _ = writeln!(out, "      *)");
    let _ = writeln!(out, "        if [[ -z \"$path\" ]]; then path=\"$word\"");
    let _ = writeln!(
        out,
        "        elif [[ \"$path\" == \"meta\" || \"$path\" == \"queue\" || \"$path\" == \"artifact\" || \"$path\" == \"kb\" || \"$path\" == \"library\" || \"$path\" == \"cache\" || \"$path\" == \"skill\" ]] && ((pos==0)); then"
    );
    let _ = writeln!(out, "          path=\"$path:$word\"");
    let _ = writeln!(out, "        else ((pos++)); fi ;;");
    let _ = writeln!(out, "    esac");
    let _ = writeln!(out, "  done");
}

fn emit_bash_dynamic_dispatch(out: &mut String) {
    let _ = writeln!(out, "  case \"$prev\" in");
    let _ = writeln!(
        out,
        "    --format) COMPREPLY=( $(compgen -W \"text json jsonl ids yaml markdown\" -- \"$cur\") ); return 0 ;;"
    );
    let _ = writeln!(
        out,
        "    -k|--kb|--exclude-kb) COMPREPLY=( $(compgen -W \"$(_fes2_dynamic \"$bin\" kbs \"$cur\" \"\" \"$cwd_opt\")\" -- \"$cur\") ); return 0 ;;"
    );
    let _ = writeln!(
        out,
        "    -t|--type|--exclude-type) COMPREPLY=( $(compgen -W \"$(_fes2_dynamic \"$bin\" types \"$cur\" \"$kb_opt\" \"$cwd_opt\")\" -- \"$cur\") ); return 0 ;;"
    );
    let _ = writeln!(
        out,
        "    --tag|--exclude-tag) COMPREPLY=( $(compgen -W \"$(_fes2_dynamic \"$bin\" tags \"$cur\" \"$kb_opt\" \"$cwd_opt\")\" -- \"$cur\") ); return 0 ;;"
    );
    let _ = writeln!(out, "  esac");
    let _ = writeln!(out, "  local full_cur=\"$cur\" colon_prefix=\"\"");
    let _ = writeln!(out, "  if [[ \"$COMP_WORDBREAKS\" == *:* ]]; then");
    let _ = writeln!(
        out,
        "    if [[ \"$cur\" == \":\" && $COMP_CWORD -ge 2 ]]; then"
    );
    let _ = writeln!(out, "      full_cur=\"${{COMP_WORDS[COMP_CWORD-1]}}:\"");
    let _ = writeln!(out, "      colon_prefix=\"${{COMP_WORDS[COMP_CWORD-1]}}\"");
    let _ = writeln!(
        out,
        "    elif [[ \"$prev\" == \":\" && $COMP_CWORD -ge 3 ]]; then"
    );
    let _ = writeln!(
        out,
        "      full_cur=\"${{COMP_WORDS[COMP_CWORD-2]}}:${{cur}}\""
    );
    let _ = writeln!(out, "      colon_prefix=\"${{COMP_WORDS[COMP_CWORD-2]}}:\"");
    let _ = writeln!(out, "    fi");
    let _ = writeln!(out, "  fi");
    let _ = writeln!(out, "  if [[ \"$full_cur\" != -* ]]; then");
    let _ = writeln!(out, "    case \"$path\" in");
    let _ = writeln!(
        out,
        "      orient) local dyn; if ((pos==0)) && [[ -z \"$colon_prefix\" ]]; then dyn=\"$(_fes2_dynamic \"$bin\" profiles \"$full_cur\" \"$kb_opt\" \"$cwd_opt\") $(_fes2_dynamic \"$bin\" ids \"$full_cur\" \"$kb_opt\" \"$cwd_opt\")\"; else dyn=\"$(_fes2_dynamic \"$bin\" ids \"$full_cur\" \"$kb_opt\" \"$cwd_opt\")\"; fi; COMPREPLY=( $(compgen -W \"$dyn\" -- \"$full_cur\") ); _fes2_strip_colon_prefix \"$colon_prefix\"; return 0 ;;"
    );
    let _ = writeln!(
        out,
        "      get|show|edit|patch|move|delete|section|neighbors|links|claims|commit|link|meta:*|queue:claim|queue:heartbeat|queue:release|queue:submit|queue:review|queue:park|queue:unpark|queue:absorb|queue:transition|queue:check-ready) COMPREPLY=( $(compgen -W \"$(_fes2_dynamic \"$bin\" ids \"$full_cur\" \"$kb_opt\" \"$cwd_opt\")\" -- \"$full_cur\") ); _fes2_strip_colon_prefix \"$colon_prefix\"; return 0 ;;"
    );
    let _ = writeln!(out, "    esac");
    let _ = writeln!(out, "  fi");
}

fn collect_bash_cases(cmd: &Command, prefix: &str, out: &mut Vec<(String, String)>) {
    let mut words = collect_subcommand_names(cmd);
    words.extend(collect_flag_tokens(cmd));
    if prefix == "guide" {
        words.push("topics".to_owned());
        words.extend(HELP_TOPIC_NAMES.iter().map(|s| (*s).to_owned()));
    } else if prefix == "completions" {
        words.extend(["bash", "zsh", "fish"].into_iter().map(str::to_owned));
    }
    words.sort();
    words.dedup();
    out.push((prefix.to_owned(), words.join(" ")));

    for sc in visible_subcommands(cmd) {
        let next = if prefix.is_empty() {
            sc.get_name().to_owned()
        } else {
            format!("{prefix}:{}", sc.get_name())
        };
        collect_bash_cases(sc, &next, out);
    }
}

fn escape_zsh(raw: &str) -> String {
    raw.replace('\\', "\\\\")
        .replace('\'', "'\\''")
        .replace(':', "\\:")
        .replace('[', "\\[")
        .replace(']', "\\]")
}

pub(crate) fn render_zsh(root: &Command) -> String {
    let mut out = String::new();
    emit_zsh_helper(&mut out);
    let _ = writeln!(out, "_fes2() {{");
    let _ = writeln!(
        out,
        "  local context state state_descr line\n  typeset -A opt_args\n  local -a subcommands"
    );
    let _ = writeln!(out, "  subcommands=(");
    for sc in visible_subcommands(root) {
        let about = sc.get_about().map(ToString::to_string).unwrap_or_default();
        let _ = writeln!(
            out,
            "    '{}:{}'",
            sc.get_name(),
            escape_zsh(about.lines().next().unwrap_or(""))
        );
    }
    let _ = writeln!(
        out,
        "    'help:Show command help or a built-in topic guide'"
    );
    let _ = writeln!(out, "  )");
    let _ = writeln!(
        out,
        "  _arguments -C \\\n    '-C[Working directory override]:dir:_files -/' \\\n    '--cwd[Working directory override]:dir:_files -/' \\\n    '--format[Output format]:format:(text json jsonl ids yaml markdown)' \\\n    '-j[JSON output]' '--json[JSON output]' '--jsonl[JSONL output]' '--ids[IDs output]' \\\n    '-v[Verbose output]' '--verbose[Verbose output]' \\\n    '--version[Print version]' '-V[Print version]' \\\n    '1:command:->cmd' '*::arg:->args'"
    );
    let _ = writeln!(out, "  case $state in");
    let _ = writeln!(
        out,
        "    cmd) _describe -t commands 'fes2 command' subcommands ;;"
    );
    let _ = writeln!(out, "    args)");
    let _ = writeln!(out, "      local prev=\"${{words[CURRENT-1]}}\"");
    let _ = writeln!(out, "      case \"$prev\" in");
    let _ = writeln!(out, "        -C|--cwd) _files -/; return ;;");
    let _ = writeln!(
        out,
        "        -k|--kb|--exclude-kb) _fes2_complete_dynamic kbs 'knowledge base'; return ;;"
    );
    let _ = writeln!(
        out,
        "        -t|--type|--exclude-type) _fes2_complete_dynamic types 'entry type'; return ;;"
    );
    let _ = writeln!(
        out,
        "        --tag|--exclude-tag) _fes2_complete_dynamic tags 'tag'; return ;;"
    );
    let _ = writeln!(out, "      esac");
    let _ = writeln!(out, "      case $line[1] in");
    render_zsh_subcommand_cases(root, &mut out);
    let topic_list = HELP_TOPIC_NAMES
        .iter()
        .map(|s| format!("'{s}'"))
        .collect::<Vec<_>>()
        .join(" ");
    let _ = writeln!(
        out,
        "        help) _values 'topic' 'topics' {topic_list} ;;"
    );
    let _ = writeln!(out, "      esac ;;");
    let _ = writeln!(out, "  esac");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "compdef _fes2 fes2 fes");
    out
}

fn emit_zsh_helper(out: &mut String) {
    let _ = writeln!(out, "#compdef fes2 fes");
    let _ = writeln!(out, "_fes2_complete_dynamic() {{");
    let _ = writeln!(
        out,
        "  local kind=\"$1\" label=\"$2\" prefix=\"${{PREFIX:-}}\""
    );
    let _ = writeln!(out, "  local bin=\"${{words[1]:-fes2}}\"");
    let _ = writeln!(out, "  local -a cmd=(\"$bin\") lines entries");
    let _ = writeln!(out, "  local i=2 w cwd_opt=\"\" kb_opt=\"\"");
    let _ = writeln!(out, "  while (( i < CURRENT )); do");
    let _ = writeln!(out, "    w=\"${{words[i]}}\"");
    let _ = writeln!(out, "    case \"$w\" in");
    let _ = writeln!(
        out,
        "      -C|--cwd) (( i + 1 < CURRENT )) && cwd_opt=\"${{words[i+1]}}\"; (( i += 2 )); continue ;;"
    );
    let _ = writeln!(out, "      --cwd=*) cwd_opt=\"${{w#--cwd=}}\" ;;");
    let _ = writeln!(
        out,
        "      -k|--kb) (( i + 1 < CURRENT )) && kb_opt=\"${{words[i+1]}}\"; (( i += 2 )); continue ;;"
    );
    let _ = writeln!(out, "      --kb=*) kb_opt=\"${{w#--kb=}}\" ;;");
    let _ = writeln!(out, "    esac");
    let _ = writeln!(out, "    (( i++ ))");
    let _ = writeln!(out, "  done");
    let _ = writeln!(out, "  [[ -n \"$cwd_opt\" ]] && cmd+=(-C \"$cwd_opt\")");
    let _ = writeln!(out, "  cmd+=(__complete \"$kind\")");
    let _ = writeln!(
        out,
        "  [[ \"$kind\" != \"kbs\" && -n \"$kb_opt\" ]] && cmd+=(-k \"$kb_opt\")"
    );
    let _ = writeln!(out, "  cmd+=(-- \"$prefix\")");
    let _ = writeln!(out, "  lines=(${{(f)\"$(\"${{cmd[@]}}\" 2>/dev/null)\"}})");
    let _ = writeln!(out, "  local line val desc");
    let _ = writeln!(out, "  for line in \"${{lines[@]}}\"; do");
    let _ = writeln!(out, "    [[ -z \"$line\" ]] && continue");
    let _ = writeln!(out, "    if [[ \"$line\" == *$'\\t'* ]]; then");
    let _ = writeln!(out, "      val=\"${{line%%$'\\t'*}}\"");
    let _ = writeln!(out, "      desc=\"${{line#*$'\\t'}}\"");
    let _ = writeln!(out, "      entries+=(\"${{val//:/\\\\:}}:$desc\")");
    let _ = writeln!(out, "    else");
    let _ = writeln!(out, "      entries+=(\"${{line//:/\\\\:}}\")");
    let _ = writeln!(out, "    fi");
    let _ = writeln!(out, "  done");
    let _ = writeln!(out, "  _describe -t \"$kind\" \"$label\" entries");
    let _ = writeln!(out, "}}");
}

fn render_zsh_subcommand_cases(root: &Command, out: &mut String) {
    for sc in visible_subcommands(root) {
        let name = sc.get_name();
        let mut pat_parts = vec![name];
        pat_parts.extend(sc.get_visible_aliases());
        let pat = pat_parts.join("|");

        let mut items = collect_subcommand_names(sc);
        items.extend(collect_flag_tokens(sc));
        if name == "guide" {
            items.push("topics".to_owned());
            items.extend(HELP_TOPIC_NAMES.iter().map(|s| (*s).to_owned()));
        } else if name == "completions" {
            items.extend(["bash", "zsh", "fish"].into_iter().map(str::to_owned));
        }
        items.sort();
        items.dedup();
        let list = items
            .iter()
            .map(|s| format!("'{}'", escape_zsh(s)))
            .collect::<Vec<_>>()
            .join(" ");
        if name == "orient" {
            let _ = writeln!(
                out,
                "        {pat}) if [[ \"$PREFIX\" == -* ]]; then _values 'options' {list}; else _fes2_complete_dynamic profiles 'orient profile'; _fes2_complete_dynamic ids 'entry'; fi ;;"
            );
        } else if matches!(
            name,
            "get"
                | "edit"
                | "patch"
                | "move"
                | "delete"
                | "section"
                | "neighbors"
                | "claims"
                | "commit"
                | "link"
        ) {
            let _ = writeln!(
                out,
                "        {pat}) if [[ \"$PREFIX\" == -* ]]; then _values 'options' {list}; else _fes2_complete_dynamic ids 'entry'; fi ;;"
            );
        } else if name == "meta" {
            let _ = writeln!(
                out,
                "        meta) if (( CURRENT >= 3 )) && [[ \"$PREFIX\" != -* ]]; then _fes2_complete_dynamic ids 'entry'; else _values 'options' {list}; fi ;;"
            );
        } else if name == "queue" {
            let _ = writeln!(
                out,
                "        queue) if (( CURRENT >= 3 )) && [[ \"$PREFIX\" != -* ]] && [[ \"${{line[2]}}\" == (claim|heartbeat|release|submit|review|park|unpark|absorb|transition|check-ready) ]]; then _fes2_complete_dynamic ids 'entry'; else _values 'options' {list}; fi ;;"
            );
        } else {
            let _ = writeln!(out, "        {pat}) _values 'options' {list} ;;");
        }
    }
}

fn escape_fish(raw: &str) -> String {
    raw.replace('\\', "\\\\").replace('\'', "\\'")
}

pub(crate) fn render_fish(root: &Command) -> String {
    let mut out = String::new();
    emit_fish_helper(&mut out);
    for bin in ["fes2", "fes"] {
        for arg in root.get_arguments() {
            if arg.is_hide_set() {
                continue;
            }
            emit_fish_flag(&mut out, bin, None, arg);
        }
        for sc in visible_subcommands(root) {
            emit_fish_subcommand(&mut out, bin, sc);
        }
        emit_fish_dynamic_hooks(&mut out, bin);
        let _ = writeln!(
            out,
            "complete -c {bin} -n '__fish_use_subcommand' -f -a 'help' -d 'Show command help or a built-in topic guide'"
        );
        for topic in std::iter::once("topics").chain(HELP_TOPIC_NAMES.iter().copied()) {
            let _ = writeln!(
                out,
                "complete -c {bin} -n '__fish_seen_subcommand_from help guide' -f -a '{topic}'"
            );
        }
        for sh in ["bash", "zsh", "fish"] {
            let _ = writeln!(
                out,
                "complete -c {bin} -n '__fish_seen_subcommand_from completions' -f -a '{sh}'"
            );
        }
    }
    out
}

fn emit_fish_helper(out: &mut String) {
    let _ = writeln!(out, "# Fish completions for fes2 / fes");
    let _ = writeln!(out, "function __fes2_complete");
    let _ = writeln!(out, "  set -l bin $argv[1]");
    let _ = writeln!(out, "  set -l kind $argv[2]");
    let _ = writeln!(out, "  set -l cur (commandline -ct)");
    let _ = writeln!(out, "  set -l tokens (commandline -opc)");
    let _ = writeln!(out, "  set -l args");
    let _ = writeln!(out, "  set -l kb_opt \"\"");
    let _ = writeln!(out, "  set -l i 2");
    let _ = writeln!(out, "  while test $i -le (count $tokens)");
    let _ = writeln!(out, "    set -l w $tokens[$i]");
    let _ = writeln!(out, "    switch $w");
    let _ = writeln!(out, "      case -C --cwd");
    let _ = writeln!(out, "        set i (math $i + 1)");
    let _ = writeln!(
        out,
        "        if test $i -le (count $tokens); set args $args -C $tokens[$i]; end"
    );
    let _ = writeln!(out, "      case '--cwd=*'");
    let _ = writeln!(
        out,
        "        set args $args -C (string replace -- '--cwd=' '' $w)"
    );
    let _ = writeln!(out, "      case -k --kb");
    let _ = writeln!(out, "        set i (math $i + 1)");
    let _ = writeln!(
        out,
        "        if test $i -le (count $tokens); set kb_opt $tokens[$i]; end"
    );
    let _ = writeln!(out, "      case '--kb=*'");
    let _ = writeln!(out, "        set kb_opt (string replace -- '--kb=' '' $w)");
    let _ = writeln!(out, "    end");
    let _ = writeln!(out, "    set i (math $i + 1)");
    let _ = writeln!(out, "  end");
    let _ = writeln!(out, "  set args $args __complete $kind");
    let _ = writeln!(out, "  if test \"$kind\" != \"kbs\" -a -n \"$kb_opt\"");
    let _ = writeln!(out, "    set args $args -k $kb_opt");
    let _ = writeln!(out, "  end");
    let _ = writeln!(out, "  $bin $args -- $cur 2>/dev/null");
    let _ = writeln!(out, "end");
}

fn emit_fish_subcommand(out: &mut String, bin: &str, sc: &Command) {
    let name = sc.get_name();
    let desc = sc.get_about().map(ToString::to_string).unwrap_or_default();
    let desc_line = escape_fish(desc.lines().next().unwrap_or(""));
    let _ = writeln!(
        out,
        "complete -c {bin} -n '__fish_use_subcommand' -f -a '{name}' -d '{desc_line}'"
    );
    for arg in sc.get_arguments() {
        if arg.is_hide_set() {
            continue;
        }
        emit_fish_flag(out, bin, Some(name), arg);
    }
    for child in visible_subcommands(sc) {
        let cname = child.get_name();
        let cdesc = child
            .get_about()
            .map(ToString::to_string)
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "complete -c {bin} -n '__fish_seen_subcommand_from {name}' -f -a '{cname}' -d '{}'",
            escape_fish(cdesc.lines().next().unwrap_or(""))
        );
        for carg in child.get_arguments() {
            if carg.is_hide_set() {
                continue;
            }
            emit_fish_flag(out, bin, Some(cname), carg);
        }
    }
}

fn emit_fish_dynamic_hooks(out: &mut String, bin: &str) {
    let no_flag = "not string match -q -- \"-*\" (commandline -ct)";
    let _ = writeln!(
        out,
        "complete -c {bin} -n '__fish_seen_subcommand_from get show edit patch move delete section neighbors links claims commit link; and {no_flag}' -f -a '(__fes2_complete {bin} ids)'"
    );
    let _ = writeln!(
        out,
        "complete -c {bin} -n '__fish_seen_subcommand_from orient; and {no_flag}' -f -a '(__fes2_complete {bin} profiles)'"
    );
    let _ = writeln!(
        out,
        "complete -c {bin} -n '__fish_seen_subcommand_from orient; and {no_flag}' -f -a '(__fes2_complete {bin} ids)'"
    );
    let _ = writeln!(
        out,
        "complete -c {bin} -s k -l kb -x -a '(__fes2_complete {bin} kbs)'"
    );
    let _ = writeln!(
        out,
        "complete -c {bin} -s t -l type -x -a '(__fes2_complete {bin} types)'"
    );
    let _ = writeln!(
        out,
        "complete -c {bin} -l tag -x -a '(__fes2_complete {bin} tags)'"
    );
}

fn emit_fish_flag(out: &mut String, bin: &str, subcmd: Option<&str>, arg: &clap::Arg) {
    let long = arg.get_long();
    let short = arg.get_short();
    if long.is_none() && short.is_none() {
        return;
    }
    let mut line = format!("complete -c {bin}");
    if let Some(sc) = subcmd {
        let _ = write!(line, " -n '__fish_seen_subcommand_from {sc}'");
    }
    if let Some(l) = long {
        let _ = write!(line, " -l '{l}'");
    }
    if let Some(s) = short {
        let _ = write!(line, " -s '{s}'");
    }
    if let Some(help) = arg.get_help() {
        let help_s = help.to_string();
        let first = help_s.lines().next().unwrap_or("");
        if !first.is_empty() {
            let _ = write!(line, " -d '{}'", escape_fish(first));
        }
    }
    let _ = writeln!(out, "{line}");
}
