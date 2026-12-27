do
    -- `do` comes first because hyprctl reads a leading dash as an option.
    --
    -- While you're talking, Backspace and Left take back the last word, and Right
    -- brings it back. So does a mouse wheel. Hyprland only sends real wheels to
    -- binds, not two-finger scrolling. Escape throws the recording away.
    if stroopy_rewind then stroopy_rewind() end
    local pid = "DAEMON_PID"
    local delay = hl.get_config("binds.scroll_event_delay")
    local binds, alive = {}, nil
    for key, action in pairs({
        BackSpace = "back", Left = "back", mouse_down = "back",
        Right = "forward", mouse_up = "forward", Escape = "cancel",
    }) do
        binds[#binds + 1] = hl.bind(key, function()
            hl.dispatch(hl.dsp.event("stroopy-" .. pid .. "-" .. action))
        end, { ignore_mods = true, repeating = not key:find("mouse") })
    end
    hl.config({ binds = { scroll_event_delay = 0 } })
    stroopy_rewind = function()
        stroopy_rewind = nil
        alive:set_enabled(false)
        for _, bind in ipairs(binds) do bind:remove() end
        hl.config({ binds = { scroll_event_delay = delay } })
    end
    -- You'd lose Backspace if the daemon died while these are on.
    alive = hl.timer(function()
        local file = io.open("/proc/" .. pid .. "/stat", "r")
        local stat = file and file:read("*l")
        if file then file:close() end
        if stroopy_rewind and (not stat or stat:match("%) Z ")) then stroopy_rewind() end
    end, { type = "repeat", timeout = 100 })
end
