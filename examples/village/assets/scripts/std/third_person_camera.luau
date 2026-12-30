-- Attach to a root camera. The authored orientation is its initial heading;
-- min_pitch/max_pitch are in degrees, the look axes are in radians and
-- distance limits and the zoom axis are in meters.
--
-- Another script aims with camera:send("aim", true) and stops with false: the
-- camera comes closer and looks over the right shoulder of its target, so that
-- the target does not cover the middle of the screen.
--
-- With camera:send("talk", { speaker = entity, room = 0.5 }) it looks the speaker
-- in the face from beside the target, and with false it returns. The face is in
-- the middle of the upper part of the screen, `room` of its height.
local style = require("scripts/village_look")

local camera_radius = 0.22
local wall_clearance = 0.06
local return_rate = 12.0
local aim_rate = 10.0
local talk_rate = 7.0
local talk_side = math.rad(28) -- from the way between the two
local face_size = 0.36 -- meters, with some room for a hat

-- How far a sphere gets from a point in a direction. Only the scenery is in
-- the way: a character behind the target must not move the camera.
local function reach(target, x, y, z, dx, dy, dz, distance)
    local hit = Scene.sphere_cast(x, y, z, dx, dy, dz, camera_radius, distance,
        { exclude = target, characters = false })
    return if hit then math.max(0, hit.distance - wall_clearance) else distance
end

-- Clamp immediately when occluded; easing is only for the outward return, so
-- even a fast orbit cannot leave the camera behind a wall.
local function ease(length, limit, dt)
    return if length > limit then limit else limit + (length - limit) * math.exp(-return_rate * dt)
end

-- Where the camera sees the face of a speaker, and its heading.
local function portrait(self, target)
    local talk = self.talk
    local x, y, z = talk.speaker:get_render_position()
    local tx, _, tz = target:get_render_position()
    if x == nil or tx == nil then
        return nil
    end
    y += self.props.face
    local lens = math.tan((self.entity:camera_fov() or math.rad(60)) / 2)
    -- The face takes a good half of its part of the screen.
    local distance = math.clamp(face_size / (1.2 * talk.room * lens), 0.8, 3)
    local way = math.atan2(tx - x, tz - z)
    local function free(side)
        local yaw = way + side
        return reach(talk.speaker, x, y, z, math.sin(yaw), 0, math.cos(yaw), distance)
    end
    if not talk.side then
        talk.side = if free(talk_side) >= free(-talk_side) then talk_side else -talk_side
    end
    distance = free(talk.side)
    local yaw = way + talk.side
    -- Lower than the face and level, so that the face is higher in the picture.
    return x + math.sin(yaw) * distance, y - distance * lens * (1 - talk.room), z + math.cos(yaw) * distance, yaw
end

return {
    on_message = function(self, name, data)
        if name == "aim" then
            self.state.aiming = data == true
        elseif name == "talk" then
            local before = self.talk
            self.talk = data or nil
            if data and before and before.speaker == data.speaker then
                self.talk.side = before.side
            end
        end
    end,
    on_late_update = function(self, dt)
        style.update(self)
        local target = self.props.target
        if not target then
            return
        end
        local x, y, z = target:get_render_position()
        if x == nil then
            return
        end

        local pitch = self.state.pitch
        local yaw = self.state.yaw
        if pitch == nil or yaw == nil then
            pitch, yaw = self.entity:get_rotation_euler()
            if pitch == nil then
                return
            end
        end
        local min_pitch = math.rad(math.clamp(self.props.min_pitch, -89, 89))
        local max_pitch = math.rad(math.clamp(self.props.max_pitch, -89, 89))
        pitch = math.clamp(pitch - Input.axis("look_y") * self.props.sensitivity,
            math.min(min_pitch, max_pitch), math.max(min_pitch, max_pitch))
        yaw = (yaw - Input.axis("look_x") * self.props.sensitivity + math.pi) % (2 * math.pi) - math.pi
        self.state.pitch, self.state.yaw = pitch, yaw

        -- Y-up; the camera's local forward is -Z. Sweep from the visible
        -- target toward the desired camera center.
        local cos_pitch = math.cos(pitch)
        local bx = math.sin(yaw) * cos_pitch
        local by = -math.sin(pitch)
        local bz = math.cos(yaw) * cos_pitch
        local shoulder = y + self.props.height
        local min_distance = math.max(0.1, math.min(self.props.min_distance, self.props.max_distance))
        local max_distance = math.max(min_distance, self.props.min_distance, self.props.max_distance)
        local zoom = Input.axis("zoom")
        local wanted = math.clamp(self.props.distance + (self.state.zoom_offset or 0) - zoom,
            min_distance, max_distance)
        if zoom ~= 0 then
            -- Persist the wheel offset, not the authored distance. Wall
            -- clipping still affects only the actual arm length below.
            self.state.zoom_offset = wanted - self.props.distance
        end

        local goal = if self.state.aiming then 1 else 0
        local aim = self.state.aim or 0
        aim = goal + (aim - goal) * math.exp(-aim_rate * dt)
        aim = if math.abs(aim - goal) < 0.001 then goal else aim
        self.state.aim = aim
        if aim > 0 then
            -- To the side first, then back from there: both ways may be short.
            local rx, rz = math.cos(yaw), -math.sin(yaw)
            local room = reach(target, x, shoulder, z, rx, 0, rz, self.props.aim_side)
            room = ease(self.state.room or room, room, dt)
            self.state.room = room
            local side = math.min(room, self.props.aim_side * aim)
            x, z = x + rx * side, z + rz * side
            wanted += (math.min(wanted, self.props.aim_distance) - wanted) * aim
        else
            self.state.room = nil
        end

        local limit = reach(target, x, shoulder, z, bx, by, bz, wanted)
        local arm = ease(self.state.arm or wanted, limit, dt)
        self.state.arm = arm
        x, y, z = x + bx * arm, shoulder + by * arm, z + bz * arm

        local near = self.near or 0
        if self.talk then
            local px, py, pz, heading = portrait(self, target)
            if px then
                self.portrait = { px, py, pz, heading }
            end
        end
        local close = if self.talk and self.portrait then 1 else 0
        near = close + (near - close) * math.exp(-talk_rate * dt)
        near = if math.abs(near - close) < 0.001 then close else near
        self.near = near
        if near > 0 then
            local px, py, pz, heading = table.unpack(self.portrait)
            x, y, z = x + (px - x) * near, y + (py - y) * near, z + (pz - z) * near
            local turn = (heading - yaw + math.pi) % (2 * math.pi) - math.pi
            pitch, yaw = pitch * (1 - near), yaw + turn * near
        end
        self.entity:set_position(x, y, z)
        self.entity:set_rotation_euler(pitch, yaw, 0)
    end,
}
