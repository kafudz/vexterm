# Maintainer: kafudz
pkgname=vexterm
pkgver=0.3.4
pkgrel=12
# Pinned source commit (bump together with pkgver/pkgrel on release).
_commit=08e3668304b6050d30aad22eca69a6f114a7f7ef
pkgdesc='Small, memory-safe terminal emulator in Rust, ported from suckless st'
arch=('x86_64' 'aarch64')
url='https://github.com/kafudz/vexterm'
license=('MIT')
conflicts=('strust')
replaces=('strust')
depends=('gcc-libs' 'glibc' 'libxkbcommon' 'wayland' 'libx11' 'libxcb' 'ttf-dejavu')
makedepends=('cargo' 'git' 'ncurses')
optdepends=('ttf-jetbrains-mono-nerd: default primary font (JetBrainsMono Nerd Font Mono)'
            'fontconfig: resolve font names given to -f'
            'noto-fonts-emoji: color emoji glyph coverage'
            'noto-fonts-cjk: full Pan-CJK fallback glyph coverage (about 299 MiB installed)'
            'adobe-source-han-sans-cn-fonts: Simplified Chinese fallback glyphs'
            'adobe-source-han-sans-jp-fonts: Japanese fallback glyphs'
            'adobe-source-han-sans-kr-fonts: Korean fallback glyphs'
            'adobe-source-han-sans-tw-fonts: Traditional Chinese (Taiwan) fallback glyphs'
            'adobe-source-han-sans-hk-fonts: Traditional Chinese (Hong Kong) fallback glyphs'
            'wqy-microhei: compact Chinese outline fallback')
source=("$pkgname::git+$url.git#commit=$_commit")
# VCS sources cannot carry a sha256sums entry; integrity comes from the
# pinned _commit above (bump it together with pkgver/pkgrel on release).
sha256sums=('SKIP')

prepare() {
  cd "$pkgname"
  export RUSTUP_TOOLCHAIN=stable
  cargo fetch --target "$(rustc -vV | sed -n 's/host: //p')"
}

build() {
  cd "$pkgname"
  export RUSTUP_TOOLCHAIN=stable
  export CARGO_TARGET_DIR=target
  cargo build --frozen --release
}

check() {
  cd "$pkgname"
  export RUSTUP_TOOLCHAIN=stable
  export CARGO_TARGET_DIR=target
  cargo test --frozen --release
}

package() {
  cd "$pkgname"
  install -Dm755 "target/release/vexterm" "$pkgdir/usr/bin/vexterm"

  # terminfo entries (vexterm, vexterm-256color)
  install -dm755 "$pkgdir/usr/share/terminfo"
  tic -sx -o "$pkgdir/usr/share/terminfo" vexterm.info

  install -Dm644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
  install -Dm644 README.md "$pkgdir/usr/share/doc/$pkgname/README.md"

  # Desktop entry and icon so application launchers detect vexterm.
  install -Dm644 vexterm.desktop "$pkgdir/usr/share/applications/vexterm.desktop"
  install -Dm644 icons/vexterm.svg "$pkgdir/usr/share/icons/hicolor/scalable/apps/vexterm.svg"
}
