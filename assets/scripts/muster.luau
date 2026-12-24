--!strict
-- While news of people of this kind is young, the people named here leave
-- their work and hold at one place, by one order to all of them. If somebody
-- has no way there, the others go without them. They stand down together once
-- the newest sighting is too old, or its place was seen empty since.
-- Whoever had their last order from the player is left alone.
local KIND = "stranger"
local NAMED = { ["plot4.1"] = true, ["plot4.2"] = true, ["plot5.1"] = true }
local PLACE = { x = 134, z = -27 }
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

-- Those of them who are at work, or those who were called from it.
local function named(ask: Ask, off: boolean): { string }
	local names = {}
	for _, one in ask.people() do
		if NAMED[one.id] and not one.fallen then
			local now = ask.person(one.id)
			-- Between deliveries they are at home and have no work to leave.
			if now.off == off and now.doing ~= "home" and now.told_by ~= "player" then
				names[#names + 1] = one.id
			end
		end
	end
	return names
end

local function muster(ask: Ask, order: Order)
	local names = named(ask, false)
	if #names == 0 then
		return
	end
	local kept: { [string]: boolean } = {}
	for _, one in order.group(names, "go", PLACE.x, PLACE.z) do
		kept[one.person] = true
	end
	local rest = {}
	for _, id in names do
		if not kept[id] then
			rest[#rest + 1] = id
		end
	end
	if #rest > 0 and #rest < #names then
		order.group(rest, "go", PLACE.x, PLACE.z)
	end
end

return {
	version = 1,
	every = 300,
	sighting = function(event, ask, order)
		if young(ask) then
			muster(ask, order)
		end
	end,
	tick = function(event, ask, order)
		if young(ask) then
			muster(ask, order)
			return
		end
		local names = named(ask, true)
		if #names > 0 then
			order.group(names, "stand_down")
		end
	end,
}
