#!/usr/bin/env bash
set -euo pipefail

# Install (or uninstall) waysaver, an example config file, and a systemd user service.
# Works from an extracted release tarball or from a cloned repository.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"

BIN_DIR="${XDG_BIN_HOME:-${HOME}/.local/bin}"
CARGO_BIN="${CARGO_HOME:-${HOME}/.cargo}/bin/waysaver"
CONFIG_ROOT="${XDG_CONFIG_HOME:-${HOME}/.config}"
CONFIG_FILE="${CONFIG_ROOT}/waysaver/config.toml"
UNIT_FILE="${CONFIG_ROOT}/systemd/user/waysaver.service"
BIN_PATH="${BIN_DIR}/waysaver"

ACTION="install"
SETUP_SYSTEMD=1
RUN_SETUP=1

usage() {
    echo "Usage: install.sh [--uninstall] [--no-systemd] [--no-setup] [-h|--help]"
}

for arg in "$@"; do
    case "${arg}" in
        --uninstall) ACTION="uninstall" ;;
        --no-systemd) SETUP_SYSTEMD=0 ;;
        --no-setup) RUN_SETUP=0 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "error: unknown option '${arg}'" >&2; usage >&2; exit 1 ;;
    esac
done

uninstall() {
    local has_systemctl=0
    if [[ "${SETUP_SYSTEMD}" -eq 1 ]] && command -v systemctl >/dev/null 2>&1; then
        has_systemctl=1
        systemctl --user disable --now waysaver.service 2>/dev/null || true
    fi
    rm -f "${UNIT_FILE}" "${BIN_PATH}"
    if [[ "${has_systemctl}" -eq 1 ]]; then
        systemctl --user daemon-reload 2>/dev/null || true
    fi
    echo "Removed ${BIN_PATH} and ${UNIT_FILE}."
    if [[ -f "${CONFIG_FILE}" ]]; then
        echo "Kept your config at ${CONFIG_FILE}."
    fi
    if [[ -f "${CARGO_BIN}" && ! "${CARGO_BIN}" -ef "${BIN_PATH}" ]]; then
        echo "Note: separate Cargo binary still exists at ${CARGO_BIN}."
    fi
}

find_binary() {
    if [[ -x "${ROOT_DIR}/waysaver" ]]; then
        echo "${ROOT_DIR}/waysaver"
    elif [[ -f "${ROOT_DIR}/Cargo.toml" ]] && command -v cargo >/dev/null 2>&1; then
        echo "Building waysaver (release)..." >&2
        cargo build --release --manifest-path "${ROOT_DIR}/Cargo.toml" >&2
        echo "${ROOT_DIR}/target/release/waysaver"
    elif [[ -x "${ROOT_DIR}/target/release/waysaver" ]]; then
        echo "${ROOT_DIR}/target/release/waysaver"
    else
        echo "error: could not find waysaver binary (run from a release tarball or build with cargo)" >&2
        exit 1
    fi
}

if [[ "${ACTION}" == "uninstall" ]]; then
    uninstall
    exit 0
fi

SRC_BIN="$(find_binary)"
install -Dm755 "${SRC_BIN}" "${BIN_PATH}"
echo "Installed binary to ${BIN_PATH}"

if [[ -f "${CARGO_BIN}" && ! "${CARGO_BIN}" -ef "${BIN_PATH}" ]]; then
    install -Dm755 "${SRC_BIN}" "${CARGO_BIN}"
    echo "Updated existing binary at ${CARGO_BIN}"
fi

if [[ "${RUN_SETUP}" -eq 1 && -t 0 && -t 1 ]]; then
    setup_args=()
    if [[ "${SETUP_SYSTEMD}" -eq 0 ]]; then
        setup_args+=(--no-systemd)
    fi
    if ! "${BIN_PATH}" setup "${setup_args[@]}"; then
        echo "Note: setup did not complete. Run '${BIN_PATH} setup' anytime to configure waysaver." >&2
    fi
else
    if [[ -f "${SCRIPT_DIR}/config.example.toml" && ! -f "${CONFIG_FILE}" ]]; then
        install -Dm644 "${SCRIPT_DIR}/config.example.toml" "${CONFIG_FILE}"
        echo "Created default config at ${CONFIG_FILE}"
    elif [[ -f "${CONFIG_FILE}" ]]; then
        echo "Kept existing config at ${CONFIG_FILE}"
    fi

    if [[ "${SETUP_SYSTEMD}" -eq 1 ]]; then
        mkdir -p "$(dirname "${UNIT_FILE}")"
        cat > "${UNIT_FILE}" <<EOF
[Unit]
Description=waysaver idle daemon (Wayland screensaver and clock)
PartOf=graphical-session.target
After=graphical-session.target
ConditionEnvironment=WAYLAND_DISPLAY

[Service]
ExecStart="${BIN_PATH}" daemon
Restart=on-failure
RestartSec=3

[Install]
WantedBy=graphical-session.target
EOF
        echo "Wrote systemd user unit to ${UNIT_FILE}"

        if command -v systemctl >/dev/null 2>&1; then
            if systemctl --user daemon-reload && systemctl --user enable waysaver.service; then
                systemctl --user restart waysaver.service || true
                echo "Enabled waysaver.service (runs automatically on login)."
            else
                echo "Note: could not contact systemd user session; run manually later:" >&2
                echo "  systemctl --user daemon-reload && systemctl --user enable --now waysaver.service" >&2
            fi
        fi
    fi

    if [[ "${RUN_SETUP}" -eq 1 ]]; then
        echo "Tip: run '${BIN_PATH} setup' in a terminal for the interactive configuration wizard."
    fi
fi

case ":${PATH}:" in
    *":${BIN_DIR}:"*) ;;
    *)
        echo "Note: ${BIN_DIR} is not on your PATH. Add it to your shell profile to run 'waysaver' directly."
        ;;
esac

RESOLVED_BIN="$(command -v waysaver 2>/dev/null || true)"
if [[ -n "${RESOLVED_BIN}" && ! "${RESOLVED_BIN}" -ef "${BIN_PATH}" && ! "${RESOLVED_BIN}" -ef "${CARGO_BIN}" ]]; then
    echo "Warning: '${RESOLVED_BIN}' appears before '${BIN_PATH}' on PATH and will run instead." >&2
fi
