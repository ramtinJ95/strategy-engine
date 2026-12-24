--!strict
-- One day on the river. By day households eat, and a site that goes short is
-- sent what it lacked. From dusk on, once a scout has told of the raiders, the
-- levy leaves its work and stands at the gate by one order. At night the
-- raiders leave the hollow, break one part of the palisade and pass the breach.
-- At dawn they go back, and the levy goes back to its work.
-- A script remembers nothing from one call to the next: it goes by the hour,
-- by where people are and by who told them last. Whoever had their last order
-- from the player is left alone.

-- Civil minutes: when each part of the day begins.
local DAWN, DUSK, NIGHT = 360, 1080, 1320
-- What the houses eat, every how many ticks, and how many units each. A house
-- with 0 eats nothing; one that is not here eats as the valley has it. It is
-- settled at dawn.
local MEAL = { good = "bread", ticks = 3600 }
local EATS = {
	{ site = "plot4", units = 1 },
	{ site = "plot5", units = 1 },
	{ site = "plot6", units = 1 },
	{ site = "plot7", units = 1 },
	{ site = "plot8", units = 1 },
	{ site = "plot9", units = 1 },
	{ site = "plot10", units = 1 },
	{ site = "plot11", units = 1 },
	{ site = "plot12", units = 1 },
}
-- Who musters, and where. News older than this many minutes calls nobody.
local LEVY = { ["plot4.1"] = true, ["plot4.3"] = true, ["plot5.2"] = true }
local GATE = { x = 134, z = -27, within = 10 }
local STALE = 960
-- Who comes at night, from where, through what and how far.
local RAIDERS = "stranger"
-- `within` so many metres they are there. The palisade is further from the
-- hollow than that, so whoever strikes it is not taken for one still there.
local HOLLOW = { x = 108, z = 2, within = 7 }
local SITE, PART = "watch2-b3", "stakes"
local BEYOND = { x = 125, z = 30, within = 10 }

-- A tick has steps for few ways: these many blows are ordered in one, and a
-- group of this many is ordered twice. The others are next.
local STRIKERS, WAVE = 4, 8
-- Ticks between two looks at the levy, and at raiders who are not yet there.
local AGAIN = 300

type Spot = { x: number, z: number, within: number }
type Raider = { id: string, x: number, z: number, walks: boolean }

local function by_day(minute: number): boolean
	return minute >= DAWN and minute < DUSK
end

local function by_night(minute: number): boolean
	return minute >= NIGHT or minute < DAWN
end

local function near(now: Raider, spot: Spot): boolean
	local x, z = now.x - spot.x, now.z - spot.z
	return x * x + z * z <= spot.within * spot.within
end

-- One order to all of them, or to the others if some have no way.
local function go(order: Order, names: { string }, to: Spot)
	if #names == 0 then
		return
	end
	local kept: { [string]: boolean } = {}
	for _, one in order.group(names, "go", to.x, to.z) do
		kept[one.person] = true
	end
	local rest = {}
	for _, id in names do
		if not kept[id] then
			rest[#rest + 1] = id
		end
	end
	if #rest > 0 and #rest < #names then
		order.group(rest, "go", to.x, to.z)
	end
end

local function told(ask: Ask): boolean
	for _, seen in ask.sightings() do
		if seen.kind == RAIDERS and seen.age <= STALE and not seen.gone then
			return true
		end
	end
	return false
end

-- Those of the levy who are at work, or those who were called from it.
local function levy(ask: Ask, off: boolean): { string }
	local names = {}
	for _, one in ask.people() do
		if LEVY[one.id] and not one.fallen then
			local now = ask.person(one.id)
			-- Between deliveries they are at home and have no work to leave.
			if now.off == off and now.doing ~= "home" and now.told_by ~= "player" then
				names[#names + 1] = one.id
			end
		end
	end
	return names
end

local function raiders(ask: Ask): { Raider }
	local all: { Raider } = {}
	for _, one in ask.people() do
		if one.kind == RAIDERS and not one.fallen then
			local now = ask.person(one.id)
			if now.told_by ~= "player" then
				all[#all + 1] = { id = one.id, x = now.x, z = now.z, walks = now.doing == "walking" }
			end
		end
	end
	return all
end

-- To one place, whoever is not there or, unless all are called, on the way.
local function move(ask: Ask, order: Order, to: Spot, all: boolean)
	local names = {}
	for _, one in raiders(ask) do
		if #names < WAVE and not near(one, to) and (all or not one.walks) then
			names[#names + 1] = one.id
		end
	end
	go(order, names, to)
end

return {
	version = 1,
	-- A civil minute, in a day of 24 minutes at normal speed.
	every = 60,
	unmet_need = function(event, ask, order)
		local request = event.request
		if request and event.coming < event.units then
			order.reorder(request, event.units - event.coming)
		end
	end,
	sighting = function(event, ask, order)
		if not by_day(event.minute) and told(ask) then
			go(order, levy(ask, false), GATE)
		end
	end,
	strike = function(event, ask, order)
		if event.site == SITE and event.part == PART and event.outcome == "breaks" then
			move(ask, order, BEYOND, true)
		end
	end,
	tick = function(event, ask, order)
		if event.minute == DAWN then
			for _, house in EATS do
				order.set_need(house.site, MEAL.good, house.units, MEAL.ticks)
			end
		end
		-- The two take turns, for want of steps.
		if event.tick % AGAIN == 0 then
			if by_day(event.minute) then
				local names = levy(ask, true)
				if #names > 0 then
					order.group(names, "stand_down")
				end
			elseif told(ask) then
				go(order, levy(ask, false), GATE)
			end
		elseif by_night(event.minute) and ask.part(SITE, PART) then
			local given = 0
			for _, one in raiders(ask) do
				if given < STRIKERS and near(one, HOLLOW) and not one.walks then
					order.strike(one.id, SITE, PART)
					given += 1
				end
			end
		elseif event.tick % AGAIN == 60 then
			move(ask, order, if by_night(event.minute) then BEYOND else HOLLOW, false)
		end
	end,
}
