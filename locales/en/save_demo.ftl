save-demo-open-door = Open door
save-demo-open-door-hint = Look at the door and press Interact.
save-demo-take-token = Take token
save-demo-take-token-hint = Take the token from the pedestal.
save-demo-interaction = [{ $key }] { $verb }
save-demo-clock = Day { $day }, { $time }
save-demo-tokens =
    { $count ->
        [one] { $count } token
       *[other] { $count } tokens
    }
save-demo-paused = Paused
save-demo-continue = Continue
save-demo-save = Save
save-demo-load = Load
save-demo-quick-label = Quick save
save-demo-saved = The game is saved.
save-demo-saved-copy = The game is saved. The older file could not be read, and its copy is kept.
save-demo-save-failed = The game is not saved. { $reason ->
    [unreadable] The older file in this slot cannot be read.
    [backup_failed] The older file cannot be read, and its copy could not be made.
    [write_failed] The file cannot be written. Check the free space on the disk.
    [cancelled] The place has changed. Save again.
   *[other] The reason is in the log.
}
save-demo-load-failed = { $reason ->
    [missing] There is no save yet.
    [damaged] The save is damaged.
    [unsupported_version] The save was made by a newer version of the game.
    [foreign] The save belongs to another game.
    [incompatible] This version of the game cannot continue from the save.
    [cancelled] The place has changed. Load again.
   *[other] The save cannot be read.
}
save-demo-language = Language
save-demo-language-en = English
save-demo-language-ru = Russian
save-demo-ui-scale = UI scale
save-demo-name = Character name
save-demo-name-hint = Enter a name
save-demo-rebind-jump = Rebind Jump ({ $key })
save-demo-rebind-interact = Rebind Interact ({ $key })
save-demo-rebind-prompt = Press a key. Escape cancels.
save-demo-reset = Restore project defaults
save-demo-quit = Quit
save-demo-unbound = Unbound
save-demo-mouse-left = Left mouse button
save-demo-mouse-right = Right mouse button
save-demo-mouse-middle = Middle mouse button
save-demo-mouse-back = Back mouse button
save-demo-mouse-forward = Forward mouse button
save-demo-volume-master = Master volume
save-demo-volume-music = Music volume
save-demo-volume-sfx = Effects volume
save-demo-volume-ui = Interface volume
save-demo-mouse = Mouse sensitivity
save-demo-talk = Talk
save-demo-talk-hint = Start a conversation.
save-demo-guard-name = Town guard
save-demo-citizen-name = Town resident
save-demo-read = Read
save-demo-read-hint = Read this book once to improve your eloquence.
save-demo-dialogue-next = Next
save-demo-dialogue-check-eloquence = Eloquence
save-demo-dialogue-check-success = success
save-demo-dialogue-check-failure = failure
save-demo-dialogue-check = [{ $name } { $difficulty }: { $result }]
save-demo-journal-hud = [{ $key }] Journal
save-demo-journal-hud-unread = [{ $key }] Journal ({ $count } unread)
save-demo-journal-title = Journal
save-demo-journal-unread = Unread entries: { $count }
save-demo-journal-close = Close
save-demo-journal-ungrouped = Ungrouped notes
save-demo-journal-group = { $title } ({ $status })
save-demo-journal-status-active = Active
save-demo-journal-status-done = Done
save-demo-journal-status-failed = Failed
save-demo-journal-own = Your note
save-demo-journal-record = Game entry
save-demo-journal-note-hint = Add a personal note.
save-demo-journal-add = Add note
save-demo-journal-remove = Remove note
save-demo-journal-revert = Restore original
save-demo-journal-original = Original: { $text }
save-demo-journal-too-long = A note can contain at most 64 KB of text.
journal-token-title = The brass token
journal-token-known = A resident knows where the brass token is hidden.
journal-token-found = I found the brass token.
