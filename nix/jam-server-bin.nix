{
  lib,
  stdenv,
  source,
  src,
}:

stdenv.mkDerivation {
  pname = "oxytide-jam-server";
  inherit (source) version;
  inherit src;

  dontUnpack = true;

  installPhase = ''
    runHook preInstall
    install -Dm755 $src $out/bin/oxytide-jam-server
    runHook postInstall
  '';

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
