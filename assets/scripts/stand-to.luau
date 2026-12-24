--!strict
-- While news of people of this kind is young, the guards leave their work and
-- stand at their posts by the gate: at once when somebody tells of them, and
-- also in a delivery that begins later. They go back once the newest sighting
-- of that kind is too old, or its place was seen empty since.
-- A script remembers nothing from one call to the next, but the orders are on
-- record. Whoever had their last one from the player is left alone, at work or
-- off it, and so is whoever has fallen: an order to one of them would be refused
-- with all the others. Whoever is off by a script's is put back, also by that of a script
-- which ran before: this text as it was before an edit, for one.
local KIND = "stranger"
local POSTS: { [string]: { x: number, z: number } } = {
	["plot4.1"] = { x = 131, z = -27 },
	["plot4.2"] = { x = 137, z = -27 },
}
-- Civil minutes.
local STALE = 120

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
		if post and not one.fallen then
			local now = ask.person(one.id)
			-- Between deliveries they are at home and have no work to leave.
			if not now.off and now.doing ~= "home" and now.told_by ~= "player" then
				order.duty(one.id, false)
				order.send(one.id, post.x, post.z)
			end
		end
	end
end

local function stand_down(ask: Ask, order: Order)
	for _, one in ask.people() do
		local now = ask.person(one.id)
		if now.off and not one.fallen and now.told_by ~= "player" then
			order.duty(one.id, true)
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
