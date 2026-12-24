--!strict
-- From one minute of the day to another, a carrier leaves the job and keeps a
-- lookout on the far bank. If there is no way out there, they stand beside
-- the bakery. When the hours are over they go back to work.
-- A script remembers nothing from one call to the next, but the orders are on
-- record: the lookout is whoever is off the job, and not by the player's
-- order. Nobody else is sent while there is one.
local FROM, UNTIL = 780, 960
local FAR_BANK = { x = 98, z = -68 }
local BY_THE_BAKERY = { x = 110, z = -90 }

return {
	version = 1,
	every = 300,
	tick = function(event, ask, order)
		local time = event.minute >= FROM and event.minute < UNTIL
		local nearest: string? = nil
		local least = 0
		for _, one in ask.people() do
			if one.fallen then
				continue
			end
			local now = ask.person(one.id)
			if now.off and now.told_by ~= "player" then
				if not time then
					order.duty(one.id, true)
				end
				return
			end
			local x, z = now.x - FAR_BANK.x, now.z - FAR_BANK.z
			local far = x * x + z * z
			local carries = one.work ~= nil and one.makes == nil
			local free = not now.off and (now.doing == "idle" or now.doing == "working")
			if carries and free and (nearest == nil or far < least) then
				nearest, least = one.id, far
			end
		end
		if time and nearest then
			local way = ask.way(nearest, FAR_BANK.x, FAR_BANK.z)
			local post = if way.metres then FAR_BANK else BY_THE_BAKERY
			order.duty(nearest, false)
			order.send(nearest, post.x, post.z)
		end
	end,
}
