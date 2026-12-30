-- A talk from a .dialogue.ron graph without any panel: the words of the speaker
-- over an arc of answers.
--
--     local arc = require("scripts/std/answer_arc")
--
--     on_update = function(self, dt) self.dt = dt end,
--     on_ui = function(self, ui)
--         local room = arc.show(self, ui, Dialogue.current(), {
--             dt = self.dt, name = "Elin",
--             next = "Next", back = "Back", start = "To the start", finish = "Leave",
--         })
--
-- Call it with nil when nobody talks, so that the next talk begins anew. `room`
-- is the part of the screen above the words, for the face of the speaker.
--
-- There are at most two arcs. The lower one is the menu that led here, with the
-- answer that was given; the upper one is open. A menu has no text of its own:
-- the line that leads to it stays over it, also when the player comes back.
--
-- The project needs the actions answer_left, answer_middle, answer_right,
-- talk_back, talk_start and talk_end, and the axis answer_scroll.
local arc = {}

local keys = { "answer_left", "answer_middle", "answer_right" }
local rate = 11 -- of every motion, per second
local lowest = 0.9 -- of the height of the screen: the answers of the lower arc

local function toward(value, goal, dt)
    return goal + (value - goal) * math.exp(-rate * dt)
end

local function short(text, letters)
    local length = utf8.len(text)
    if length == nil or length <= letters then
        return text
    end
    return string.sub(text, 1, utf8.offset(text, letters) - 1) .. "…"
end

-- Three answers can be given, the others wait beside them: the number of the
-- one in the middle.
local function middle(count, wanted)
    return if count > 3 then math.clamp(wanted, 2, count - 1) else (count + 1) / 2
end

-- Which key gives an answer. Two of them leave the middle one out.
local function key_of(count, index, center)
    if count == 2 then
        return if index == 1 then 1 else 3
    end
    return index - center + 2
end

-- How far an answer is from the middle of the arc, and how much lower.
local function place(count, far)
    local step = if count > 3 then 0.19 else 0.27
    local x = if far <= 1 then far * step
        -- Wide answers give way to narrow ones.
        elseif far <= 2 then step + (far - 1) * 0.135
        else step + 0.135 + (far - 2) * 0.105
    local bend = 1.4 * x / 0.19
    return x, 0.04 * (math.sqrt(1 + bend * bend) - 1)
end

local function row_of(view, node, count, chosen)
    local row = view.rows[node]
    if not row then
        row = { center = middle(count, chosen or 2), opacity = 0, height = 0, top = 0 }
        row.scroll = row.center
        view.rows[node] = row
    end
    row.center = middle(count, row.center)
    row.used = true
    return row
end

-- Draw an arc whose middle answer ends at the height `goal`. Returns the number
-- of an answer that was clicked.
local function draw(ui, row, node, answers, goal, look)
    local count = #answers
    row.scroll = toward(row.scroll, row.center, look.dt)
    -- The heights are known when the texts have been on the screen.
    if row.height > 0 then
        row.opacity = toward(row.opacity, 1, look.dt)
        row.base = toward(row.base or goal, goal, look.dt)
    else
        row.base = goal
    end
    -- All arcs have one bend, so the whole height of a text counts for the arc
    -- above, and only what is over the middle for the words of the speaker.
    local clicked, height, top = nil, 0, 0
    for index, answer in ipairs(answers) do
        local offset = index - row.scroll
        local far = math.abs(offset)
        local key = key_of(count, index, row.center)
        local near = key >= 1 and key <= 3
        if far < 3.5 then
            local x, drop = place(count, far)
            local aside = math.clamp(far - 1, 0, 1)
            local wide = if count > 3 then 0.175 else 0.25
            local opacity = if near then 1 else 0.55 * math.min(1, 3.5 - far)
            local color = look.text
            if row.hovered == answer.id or look.chosen == answer.id then
                color = look.accent
            elseif look.chosen then
                opacity *= 0.6
            end
            local at = look.left + look.width * (0.5 + (if offset < 0 then -x else x))
            local bottom = row.base + drop * look.height
            local shown = ui:text(
                `{node}/{answer.id}`,
                if far > 1.5 then short(answer.text, 28) else answer.text,
                at,
                bottom,
                {
                    pivot = "bottom",
                    width = look.width * (wide + (0.1 - wide) * aside),
                    size = look.size * (1 - 0.25 * aside),
                    color = color,
                    opacity = opacity * row.opacity,
                    clickable = look.chosen == nil,
                }
            )
            if shown.clicked then
                clicked = index
            end
            if shown.hovered then
                row.hovered = answer.id
            elseif row.hovered == answer.id then
                row.hovered = nil
            end
            local above = shown.height
            if near and above > 0 then
                if look.keys then
                    ui:text(`{node}/key-{key}`, look.keys[key], at, bottom - shown.height, {
                        pivot = "bottom",
                        size = look.size * 0.75,
                        color = look.accent,
                        opacity = row.opacity,
                    })
                    above += look.size
                end
                top = math.max(top, above - drop * look.height)
            end
            height = math.max(height, above)
        end
    end
    row.height, row.top = height, top
    return clicked
end

-- What is said, and what can be answered to it.
local function read(self, current, options)
    local memory = self.state.answer_arc
    local lines = memory.lines
    if current.next_is_menu then
        memory.saying = { text = current.text, args = current.args }
        Dialogue.continue()
    elseif memory.saying then
        lines[current.node] = memory.saying
        memory.saying = nil
    end
    local line = if current.text ~= nil then current else lines[current.node]
    local talk = {
        text = if line and line.text then Loc.t(line.text, line.args) else "",
        node = current.node,
        depth = current.depth,
        answers = {},
    }
    if current.next_is_menu then
        -- The menu opens in the next frame. Until then the answers stay as
        -- they were.
        local last = self.answer_arc.talk or talk
        talk.waits = true
        talk.node, talk.depth, talk.answers, talk.previous = last.node, last.depth, last.answers, last.previous
        return talk
    end
    for _, choice in ipairs(current.choices) do
        table.insert(talk.answers, { id = choice.id, text = Loc.t(choice.text, choice.args) })
    end
    if current.can_continue then
        talk.answers = { { id = "next", text = options.next } }
        talk.continues = true
    end
    local previous = current.previous
    if previous then
        talk.previous = { node = previous.node, chosen = previous.chosen, answers = {} }
        for index, choice in ipairs(previous.choices) do
            table.insert(talk.previous.answers, { id = choice.id, text = Loc.t(choice.text, choice.args) })
            if choice.id == previous.chosen then
                talk.previous.index = index
            end
        end
    end
    return talk
end

-- Which answer the player gives: a click, a key, or neither.
local function pick(view, talk, row, clicked)
    local count = #talk.answers
    view.wheel -= Input.axis("answer_scroll")
    local steps = if view.wheel < 0 then math.ceil(view.wheel) else math.floor(view.wheel)
    view.wheel -= steps
    local center = row.center
    row.center = middle(count, center + steps)
    if clicked then
        local key = key_of(count, clicked, center)
        if key >= 1 and key <= 3 then
            return talk.answers[clicked]
        end
        -- Only its beginning was readable.
        row.center = middle(count, clicked)
        return nil
    end
    for index, answer in ipairs(talk.answers) do
        local action = keys[key_of(count, index, center)]
        if action and Input.action_just_pressed(action) then
            return answer
        end
    end
    return nil
end

local function hints(ui, look, talk, options)
    local rows = {
        { action = "talk_back", text = options.back, works = talk.depth > 0 },
        { action = "talk_start", text = options.start, works = talk.depth > 0 },
        { action = "talk_end", text = options.finish, works = true },
    }
    local pressed
    for index, hint in ipairs(rows) do
        local y = look.height * 0.62 + (index - 1) * look.size * 1.7
        local shown = ui:text(hint.action, `{look.key(hint.action)}  {hint.text}`, look.left + look.width * 0.985, y, {
            pivot = "right",
            size = look.size * 0.85,
            color = look.text,
            opacity = if hint.works then 0.85 else 0.3,
            clickable = hint.works,
        })
        if hint.works and (shown.clicked or Input.action_just_pressed(hint.action)) then
            pressed = hint.action
        end
    end
    return pressed
end

-- Further options: `key(action)` names a key, `text` and `accent` are colors,
-- `left` and `right` are points at the edges that a panel of the game takes.
function arc.show(self, ui, current, options)
    if current == nil then
        self.answer_arc = nil
        self.state.answer_arc = nil
        return nil
    end
    if self.state.answer_arc == nil then
        self.state.answer_arc = { lines = {} }
    end
    local view = self.answer_arc
    if view == nil then
        view = { rows = {}, wheel = 0, shown = 0 }
        self.answer_arc = view
    end
    local talk = read(self, current, options)
    view.talk = talk

    local width, height = ui:size()
    local left = options.left or 0
    local dt = options.dt or 1 / 60
    local key = options.key or function(action)
        return Settings.binding(action) or ""
    end
    local look = {
        dt = dt,
        left = left,
        width = width - left - (options.right or 0),
        height = height,
        size = height / 42 * Settings.ui_scale(),
        text = options.text or { 249, 242, 222 },
        accent = options.accent or { 236, 178, 104 },
        key = key,
    }

    local base = height * lowest
    for _, row in pairs(view.rows) do
        row.used = false
    end
    local previous = talk.previous
    if previous then
        local row = row_of(view, previous.node, #previous.answers, previous.index)
        look.chosen = previous.chosen
        draw(ui, row, previous.node, previous.answers, base, look)
        look.chosen = nil
        base -= row.height + look.size * 0.5
    end
    look.keys = { key(keys[1]), key(keys[2]), key(keys[3]) }
    local row = row_of(view, talk.node, #talk.answers)
    local clicked = draw(ui, row, talk.node, talk.answers, base, look)
    for node, other in pairs(view.rows) do
        if not other.used then
            view.rows[node] = nil
        end
    end

    -- The words of the speaker appear anew with every line.
    if view.text ~= talk.text then
        view.text, view.shown = talk.text, 0
    end
    view.shown = math.min(1, view.shown + 5 * dt)
    local x, bottom = left + look.width / 2, row.base - row.top - look.size * 0.8
    local said = ui:text("said", talk.text, x, bottom, {
        pivot = "bottom",
        width = look.width * 0.62,
        size = look.size * 1.15,
        color = look.text,
        opacity = view.shown,
    })
    local top = bottom - said.height
    if options.name then
        ui:text("speaker", options.name, x, top - look.size * 0.2, {
            pivot = "bottom",
            size = look.size * 0.9,
            color = look.accent,
            opacity = if said.height > 0 then 1 else 0,
        })
        top -= look.size * 1.4
    end

    local pressed = hints(ui, look, talk, options)
    if not talk.waits then
        local answer = pick(view, talk, row, clicked)
        if pressed == "talk_back" then
            Dialogue.back()
        elseif pressed == "talk_start" then
            Dialogue.back(talk.depth)
        elseif pressed == "talk_end" then
            Dialogue.finish()
        elseif answer and talk.continues then
            Dialogue.continue()
        elseif answer then
            Dialogue.choose(answer.id)
        end
    end
    return if said.height > 0 then math.clamp(top / height, 0.2, 0.5) else 0.5
end

return arc
