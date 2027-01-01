{
  lib,
  stdenv,
  autoPatchelfHook,
  unzip,
  alsa-lib,
  source,
  src,
}:

let
  inherit (stdenv.hostPlatform) isLinux isDarwin;
in
stdenv.mkDerivation {
  pname = "oxytide";
  inherit (source) version;
  inherit src;

  dontUnpack = true;
  # on macOS any change to the program would break its signature
  dontFixup = isDarwin;

  nativeBuildInputs = lib.optionals isLinux [ autoPatchelfHook ] ++ lib.optionals isDarwin [ unzip ];
  buildInputs = lib.optionals isLinux [
    alsa-lib
    stdenv.cc.cc.lib
  ];
  appendRunpaths = lib.optionals isLinux [ (lib.makeLibraryPath source.runtimeLibraries) ];

  installPhase = ''
    runHook preInstall
  ''
  + lib.optionalString isLinux ''
    install -Dm755 $src $out/bin/oxytide
    install -Dm644 ${../assets/oxytide.desktop} $out/share/applications/oxytide.desktop
    install -Dm644 ${../assets/icon.png} $out/share/icons/hicolor/256x256/apps/oxytide.png
  ''
  + lib.optionalString isDarwin ''
    mkdir -p $out/Applications $out/bin
    unzip -q $src -d $out/Applications
    ln -s ../Applications/Oxytide.app/Contents/MacOS/oxytide $out/bin/oxytide
  ''
  + ''
    runHook postInstall
  '';

  passthru = { inherit (source) runtimeLibraries; };

  meta = {
    inherit (source.meta)
      description
      homepage
      license
      mainProgram
      platforms
      ;
    sourceProvenance = [ lib.sourceTypes.binaryNativeCode ];
  };
}
