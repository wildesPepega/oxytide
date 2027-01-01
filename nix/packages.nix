pkgs:

let
  inherit (pkgs) lib;
  inherit (pkgs.stdenv.hostPlatform) system;
  release = lib.importJSON ./release.json;

  assets = {
    oxytide = {
      x86_64-linux = "oxytide-linux-x86_64";
      aarch64-darwin = "oxytide-macos-universal.zip";
      x86_64-darwin = "oxytide-macos-universal.zip";
    };
    jam-server = {
      x86_64-linux = "oxytide-jam-server-linux-x86_64";
      aarch64-linux = "oxytide-jam-server-linux-aarch64";
    };
  };

  # A tag is older than the hashes of its own release, so a flake pinned to a tag still has the
  # release before it in release.json. Building from source gives it the version it asks for.
  released =
    name: file: source:
    let
      asset = assets.${name}.${system} or null;
    in
    if asset == null || source.version != release.version then
      source
    else
      pkgs.callPackage file {
        inherit source;
        src = pkgs.fetchurl {
          url = "https://github.com/wildesPepega/oxytide/releases/download/v${release.version}/${asset}";
          sha256 = release.sha256.${asset};
        };
      };
in
rec {
  oxytide = released "oxytide" ./package-bin.nix oxytide-source;
  oxytide-source = pkgs.callPackage ./package.nix { };
  jam-server = released "jam-server" ./jam-server-bin.nix jam-server-source;
  jam-server-source = pkgs.callPackage ./jam-server.nix { };
}
