murmur:
{ config, lib, ... }:

let
  cfg = config.services.murmur;
in {
  options.services.murmur = {
    enable = lib.mkEnableOption ''
      Murmur voice typing. Put cohere-transcribe-2.0-nano-Q8_0.gguf and
      mmproj-cohere-transcribe-2.0-nano-Q8_0.gguf in
      ~/.local/share/murmur/models for speech, and s1-mini-q4_k_m.gguf
      for cleanup (enabled by default). Optional sound detection also
      needs s2-bonk-nano-head-fp32.safetensors there. Murmur manages
      ~/.config/murmur/config.toml itself
    '';
    package = lib.mkOption {
      type = lib.types.package;
      default = murmur;
      description = "Murmur package to install and run.";
    };
  };

  config = lib.mkIf cfg.enable {
    home.packages = [ cfg.package ];
    # CachyOS launchers do not search the Nix profile by default.
    xdg.dataFile."applications/murmur.desktop".source = "${cfg.package}/share/applications/murmur.desktop";

    systemd.user.services.murmurd = {
      Unit = {
        Description = "Crumble voice typing";
        After = [ "graphical-session.target" "pipewire.service" ];
        PartOf = [ "graphical-session.target" ];
      };
      Service = {
        ExecStart = "${cfg.package}/bin/murmurd";
        Restart = "on-failure";
        RestartSec = 2;
        UMask = "0077";
      };
      Install.WantedBy = [ "graphical-session.target" ];
    };
  };
}
