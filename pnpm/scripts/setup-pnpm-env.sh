#!/bin/sh

_pnpm_home_setup() {
    if [ -n "${PNPM_HOME:-}" ]; then
        export PNPM_HOME
    elif [ -n "${XDG_STATE_HOME:-}" ]; then
        PNPM_HOME="${XDG_STATE_HOME%/}/pnpm"
        export PNPM_HOME
    elif [ -n "${HOME:-}" ]; then
        PNPM_HOME="${HOME%/}/.local/state/pnpm"
        export PNPM_HOME
    else
        return 0
    fi

    mkdir -p -- "$PNPM_HOME" || return 0

    if [ ! -e "$PNPM_HOME/pnpm" ] && [ ! -e "$PNPM_HOME/bin/pnpm" ] && command -v pnpm >/dev/null 2>&1; then
        pnpm setup || :
    fi

    case ":$PATH:" in
        *":$PNPM_HOME:"*) ;;
        *)
            PATH="$PNPM_HOME${PATH:+:$PATH}"
            export PATH
            ;;
    esac

    return 0
}

_pnpm_home_setup >/dev/null 2>&1 || true
unset -f _pnpm_home_setup 2>/dev/null || true
: