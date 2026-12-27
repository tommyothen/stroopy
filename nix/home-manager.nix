stroopy:
{ config, lib, ... }:

let
  cfg = config.services.stroopy;
in {
  options.services.stroopy = {
    enable = lib.mkEnableOption ''
      Stroopy voice typing. Put cohere-transcribe-2.0-nano-Q8_0.gguf and
      mmproj-cohere-transcribe-2.0-nano-Q8_0.gguf in
      ~/.local/share/stroopy/models for speech, and s1-mini-q4_k_m.gguf
      for cleanup (enabled by default). Optional sound detection also
      needs s2-bonk-nano-head-fp32.safetensors there. Stroopy manages
      ~/.config/stroopy/config.toml itself
    '';
    package = lib.mkOption {
      type = lib.types.package;
      default = stroopy;
      description = "Stroopy package to install and run.";
    };
  };

  config = lib.mkIf cfg.enable {
    home.packages = [ cfg.package ];
    # CachyOS launchers do not search the Nix profile by default.
    xdg.dataFile."applications/stroopy.desktop".source = "${cfg.package}/share/applications/stroopy.desktop";

    systemd.user.services.stroopyd = {
      Unit = {
        Description = "Stroopy voice typing";
        After = [ "graphical-session.target" "pipewire.service" ];
        PartOf = [ "graphical-session.target" ];
      };
      Service = {
        ExecStart = "${cfg.package}/bin/stroopyd";
        Restart = "on-failure";
        RestartSec = 2;
        UMask = "0077";
      };
      Install.WantedBy = [ "graphical-session.target" ];
    };
  };
}
