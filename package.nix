{
  lib,
  rustPlatform,
  pkg-config,
  wrapGAppsHook4,
  gtk4,
  gtk4-layer-shell,
}:

rustPlatform.buildRustPackage {
  pname = "ezstickynotes";
  version = (lib.importTOML ./Cargo.toml).package.version;
  src = lib.cleanSource ./.;
  cargoLock.lockFile = ./Cargo.lock;

  nativeBuildInputs = [
    pkg-config
    wrapGAppsHook4
  ];

  buildInputs = [
    gtk4
    gtk4-layer-shell
  ];

  postInstall = ''
    install -Dm644 assets/ezstickynotes.svg \
      $out/share/icons/hicolor/scalable/apps/ezstickynotes.svg
    install -Dm644 packaging/ezstickynotes.desktop \
      $out/share/applications/ezstickynotes.desktop
    install -Dm644 packaging/ezstickynotes.service \
      $out/share/systemd/user/ezstickynotes.service

    substituteInPlace $out/share/applications/ezstickynotes.desktop \
      --replace-fail 'Exec=ezstickynotes' "Exec=$out/bin/ezstickynotes"
    substituteInPlace $out/share/systemd/user/ezstickynotes.service \
      --replace-fail 'ExecStart=/usr/bin/ezstickynotes' "ExecStart=$out/bin/ezstickynotes"
  '';

  meta = {
    description = "Wayland-native, markdown-based desktop sticky notes";
    homepage = "https://github.com/Nimbus-Shikhar/EZstickynotes";
    license = lib.licenses.mit;
    platforms = lib.platforms.linux;
    mainProgram = "ezstickynotes";
  };
}
