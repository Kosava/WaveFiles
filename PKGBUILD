# Maintainer: Alen
# Build from this very folder:   makepkg -si
pkgname=wavefiles
provides=('slintcommander=0.5.0')
conflicts=('slintcommander')
replaces=('slintcommander')
pkgver=0.5.0
pkgrel=4
pkgdesc='WaveFiles - native dual-pane file manager (Rust + Slint) with tabs, drag & drop, thumbnails and mounting'
arch=('x86_64' 'aarch64')
license=('MIT')
depends=('python' 'cairo' 'fontconfig' 'libxkbcommon' 'wayland' 'libx11' 'mesa' 'gcc-libs' 'glibc')
makedepends=('cargo')
optdepends=('udisks2: mount / unmount drives from the sidebar'
            'plocate: fast indexed Home search'
            'gvfs: network mounts and SFTP'
            'gvfs-smb: Windows network shares'
            'python-gobject: system login dialogs for SFTP and SMB'
            'gtk3: graphical network login and password saving'
            'gnome-keyring: Secret Service provider for saved passwords'
            'ffmpeg: video thumbnails and duration'
            'poppler: PDF first-page thumbnails'
            '7zip: open .7z / .rar archives when libarchive cannot'
            'gvfs-mtp: Android phones (MTP) in the sidebar'
            'libarchive: built-in compress / extract (bsdtar)'
            'file-roller: archive manager for Compress / Extract'
            'ark: archive manager for Compress / Extract'
            'foot: terminal for "Open terminal here"'
            'xdg-utils: default applications for Open')
options=('!lto')
# the sources are the folder this PKGBUILD lives in
source=()
sha256sums=()

prepare() {
  cd "$startdir"
  export RUSTUP_TOOLCHAIN=stable
  cargo fetch --locked --target "$(rustc -vV | sed -n 's/host: //p')"
}

build() {
  cd "$startdir"
  export RUSTUP_TOOLCHAIN=stable
  export CARGO_TARGET_DIR="$srcdir/target"
  cargo build --release --frozen -p slintcommander
}

check() {
  grep -Fxq "## $pkgver-$pkgrel" "$startdir/CHANGELOG.md" || return 1
  cd "$startdir"
  export RUSTUP_TOOLCHAIN=stable
  export CARGO_TARGET_DIR="$srcdir/target"
  cargo test --frozen --workspace
}

package() {
  cd "$startdir"
  install -Dm755 "$srcdir/target/release/slintcommander" "$pkgdir/usr/bin/wavefiles"
  ln -s wavefiles "$pkgdir/usr/bin/slintcommander"
  install -Dm644 packaging/icons/wavefiles.svg "$pkgdir/usr/share/icons/hicolor/scalable/apps/wavefiles.svg"
  install -Dm644 packaging/wavefiles.desktop "$pkgdir/usr/share/applications/wavefiles.desktop"
  # Keep existing inode/directory associations without a second launcher.
  sed "/^Type=Application/a NoDisplay=true" packaging/wavefiles.desktop > "$pkgdir/usr/share/applications/slintcommander.desktop"
  for s in 16 24 32 48 64 128 256 512; do
    install -Dm644 "packaging/icons/$s.png" "$pkgdir/usr/share/icons/hicolor/${s}x${s}/apps/wavefiles.png"
  done
  install -Dm644 packaging/icons/256.png "$pkgdir/usr/share/pixmaps/wavefiles.png"
  install -Dm644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
  install -Dm644 README.md "$pkgdir/usr/share/doc/$pkgname/README.md"
  install -Dm644 CHANGELOG.md "$pkgdir/usr/share/doc/$pkgname/CHANGELOG.md"
  install -Dm644 ARCHITECTURE.md "$pkgdir/usr/share/doc/$pkgname/ARCHITECTURE.md"
}
