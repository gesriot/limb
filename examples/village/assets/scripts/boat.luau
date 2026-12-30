-- Keeps the boat on the waves at its mooring. Only on_late_update knows the
-- surface that this frame shows.
local sway = 0.5 -- of the slope of the water; the boat is longer than most waves

return {
    on_late_update = function(self)
        local e = self.entity
        local x, _, z = e:get_world_position()
        local surface = Water.height_at(x, z)
        if not surface then
            return
        end
        local yaw = self.state.yaw
        if not yaw then
            _, yaw = e:get_rotation_euler()
            self.state.yaw = yaw
        end
        local nx, ny, nz = Water.normal_at(x, z)
        -- The slope along the boat and across it.
        local c, s = math.cos(yaw), math.sin(yaw)
        local across, along = c * nx - s * nz, s * nx + c * nz
        e:set_position(x, surface, z)
        e:set_rotation_euler(sway * math.atan2(along, ny), yaw, -sway * math.atan2(across, ny))
    end,
}
