#!/usr/bin/env bash
set -euo pipefail

# Install (or uninstall) waysaver, an example config file, and a systemd user service.
# Works from an extracted release tarball or from a cloned repository.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"

BIN_DIR="${XDG_BIN_HOME:-${HOME}/.local/bin}"
CONFIG_ROOT="${XDG_CONFIG_HOME:-${HOME}/.config}"
CONFIG_DIR="${CONFIG_ROOT}/waysaver"
CONFIG_FILE="${CONFIG_DIR}/config.toml"
UNIT_DIR="${CONFIG_ROOT}/systemd/user"
UNIT_FILE="${UNIT_DIR}/waysaver.service"

BIN_PATH="${BIN_DIR}/waysaver"

ACTION="install"
SETUP_SYSTEMD=1

usage() {
    cat <<'EOF'
Usage: install.sh [OPTIONS]

Options:
  --uninstall    Stop/disable the service and remove the binary and unit file
                 (keeps your config.toml).
  --no-systemd   Skip installing/enabling the systemd user service.
  -h, --help     Show this help message.
EOF
}

for arg in "$@"; do
    case "${arg}" in
        --uninstall) ACTION="uninstall" ;;
        --no-systemd) SETUP_SYSTEMD=0 ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "error: unknown option '${arg}'" >&2
            usage >&2
            exit 1
            ;;
    esac
done

uninstall() {
    if [[ "${SETUP_SYSTEMD}" -eq 1 ]] && command -v systemctl >/dev/null 2>&1; then
        systemctl --user disable --now waysaver.service 2>/dev/null || true
    fi
    rm -f "${UNIT_FILE}" "${BIN_PATH}"
    if [[ "${SETUP_SYSTEMD}" -eq 1 ]] && command -v systemctl >/dev/null 2>&1; then
        systemctl --user daemon-reload 2>/dev/null || true
    fi
    echo "Removed ${BIN_PATH} and ${UNIT_FILE}."
    if [[ -f "${CONFIG_FILE}" ]]; then
        echo "Kept your config at ${CONFIG_FILE}."
    fi
}

find_binary() {
    if [[ -x "${ROOT_DIR}/waysaver" ]]; then
        echo "${ROOT_DIR}/waysaver"
    elif [[ -x "${SCRIPT_DIR}/waysaver" ]]; then
        echo "${SCRIPT_DIR}/waysaver"
    elif [[ -x "${ROOT_DIR}/target/release/waysaver" ]]; then
        echo "${ROOT_DIR}/target/release/waysaver"
    elif [[ -f "${ROOT_DIR}/Cargo.toml" ]] && command -v cargo >/dev/null 2>&1; then
        echo "Building waysaver (release)..." >&2
        cargo build --release --manifest-path "${ROOT_DIR}/Cargo.toml" >&2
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

if [[ -f "${SCRIPT_DIR}/config.example.toml" && ! -f "${CONFIG_FILE}" ]]; then
    install -Dm644 "${SCRIPT_DIR}/config.example.toml" "${CONFIG_FILE}"
    echo "Created default config at ${CONFIG_FILE}"
elif [[ -f "${CONFIG_FILE}" ]]; then
    echo "Kept existing config at ${CONFIG_FILE}"
fi

if [[ "${SETUP_SYSTEMD}" -eq 1 ]]; then
    mkdir -p "${UNIT_DIR}"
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

case ":${PATH}:" in
    *":${BIN_DIR}:"*) ;;
    *)
        echo "Note: ${BIN_DIR} is not on your PATH. Add it to your shell profile to run 'waysaver' directly."
        ;;
esac
