--!strict
-- From one minute of the day to another, a carrier leaves the job and stands
-- watch in front of the gate. If there is no way there, they stand on this
-- side of it. When the watch is over they go back to work.
-- A script remembers nothing from one call to the next: the watch is whoever
-- is off the job, and nobody else is sent while there is one.
local FROM, UNTIL = 1050, 1200
local BEFORE_THE_GATE = { x = 125, z = 30 }
local BEHIND_IT = { x = 110, z = 30 }

return {
	version = 1,
	every = 300,
	tick = function(event, ask, order)
		local on_duty = event.minute >= FROM and event.minute < UNTIL
		local nearest: string? = nil
		local least = 0
		for _, one in ask.people() do
			local now = ask.person(one.id)
			if now.off then
				if not on_duty then
					order.duty(one.id, true)
				end
				return
			end
			local x, z = now.x - BEFORE_THE_GATE.x, now.z - BEFORE_THE_GATE.z
			local far = x * x + z * z
			local free = now.doing == "idle" or now.doing == "working"
			if free and (nearest == nil or far < least) then
				nearest, least = one.id, far
			end
		end
		if on_duty and nearest then
			local way = ask.way(nearest, BEFORE_THE_GATE.x, BEFORE_THE_GATE.z)
			local post = if way.metres then BEFORE_THE_GATE else BEHIND_IT
			order.duty(nearest, false)
			order.send(nearest, post.x, post.z)
		end
	end,
}
