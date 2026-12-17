set -eu

REPO_URL="${RIM_REPO_URL:-https://github.com/EzraX21/Rim.git}"
SRC_DIR="${RIM_SRC_DIR:-$HOME/.local/share/rim}"
BIN_DIR="${RIM_BIN_DIR:-$HOME/.local/bin}"

if ! command -v git >/dev/null 2>&1; then
    echo "error: git is required" >&2
    exit 1
fi

if ! command -v cargo >/dev/null 2>&1 && [ -f "$HOME/.cargo/env" ]; then
    . "$HOME/.cargo/env"
fi

if ! command -v cargo >/dev/null 2>&1; then
    if ! command -v curl >/dev/null 2>&1; then
        echo "error: curl is required to install Rust" >&2
        exit 1
    fi
    echo "Installing Rust toolchain with rustup..."
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
    . "$HOME/.cargo/env"
fi

if [ -d "$SRC_DIR/.git" ]; then
    git -C "$SRC_DIR" pull --ff-only
else
    mkdir -p "$(dirname "$SRC_DIR")"
    git clone --depth 1 "$REPO_URL" "$SRC_DIR"
fi

cargo build --release --manifest-path "$SRC_DIR/Cargo.toml"
mkdir -p "$BIN_DIR"
cp "$SRC_DIR/target/release/rim" "$BIN_DIR/rim"
chmod 755 "$BIN_DIR/rim"

case ":$PATH:" in
    *":$BIN_DIR:"*)
        ;;
    *)
        export_line="export PATH=\"$BIN_DIR:\$PATH\""
        found=0
        for rc in "$HOME/.profile" "$HOME/.bashrc" "$HOME/.zshrc"; do
            if [ -f "$rc" ]; then
                found=1
                if ! grep -Fq "$BIN_DIR" "$rc"; then
                    printf '\n%s\n' "$export_line" >> "$rc"
                fi
            fi
        done
        if [ -d "$HOME/.config/fish" ]; then
            fish_rc="$HOME/.config/fish/config.fish"
            if [ -f "$fish_rc" ] && ! grep -Fq "$BIN_DIR" "$fish_rc"; then
                printf '\nfish_add_path %s\n' "$BIN_DIR" >> "$fish_rc"
            fi
        fi
        if [ "$found" -eq 0 ]; then
            printf '%s\n' "$export_line" >> "$HOME/.profile"
        fi
        echo "Added $BIN_DIR to PATH. Restart your shell or run:"
        echo "  export PATH=\"$BIN_DIR:\$PATH\""
        ;;
esac

echo "Installed rim to $BIN_DIR/rim"
