--!strict
-- While news of people of this kind is young, the guards leave their work and
-- stand at their posts by the gate: at once when somebody tells of them, and
-- also in a delivery that begins later. They go back once the newest sighting
-- of that kind is too old, or its place was seen empty since.
-- A script remembers nothing from one call to the next. The guards it sent
-- are those who are off the job and stand at their post, so whoever the
-- player took off and sent elsewhere is left alone.
local KIND = "stranger"
local POSTS: { [string]: { x: number, z: number } } = {
	["plot4.1"] = { x = 131, z = -27 },
	["plot4.2"] = { x = 137, z = -27 },
}
-- Civil minutes.
local STALE = 120
-- Metres. Whoever finds somebody on their post stands beside it.
local BESIDE = 3

local function young(ask: Ask): boolean
	for _, seen in ask.sightings() do
		if seen.kind == KIND and seen.age <= STALE and not seen.gone then
			return true
		end
	end
	return false
end

local function stand_to(ask: Ask, order: Order)
	for _, one in ask.people() do
		local post = POSTS[one.id]
		if post then
			local now = ask.person(one.id)
			-- Between deliveries they are at home and have no work to leave.
			if not now.off and now.doing ~= "home" then
				order.duty(one.id, false)
				order.send(one.id, post.x, post.z)
			end
		end
	end
end

local function stand_down(ask: Ask, order: Order)
	for _, one in ask.people() do
		local post = POSTS[one.id]
		if post then
			local now = ask.person(one.id)
			local x, z = now.x - post.x, now.z - post.z
			if now.off and now.doing ~= "walking" and x * x + z * z <= BESIDE * BESIDE then
				order.duty(one.id, true)
			end
		end
	end
end

return {
	version = 1,
	every = 300,
	sighting = function(event, ask, order)
		if young(ask) then
			stand_to(ask, order)
		end
	end,
	tick = function(event, ask, order)
		if young(ask) then
			stand_to(ask, order)
		else
			stand_down(ask, order)
		end
	end,
}
