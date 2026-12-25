--!strict
-- One day on the river. By day households eat, and a site that goes short is
-- sent what it lacked. From dusk on, once a scout has told of the raiders, the
-- levy leaves its work and stands at the gate by one order. At night the
-- raiders leave the hollow, break one part of the palisade, pass the breach and
-- strike whom they see. Once one has fallen they are done for that night. At
-- dawn they go back, and the levy goes back to its work.
-- A script remembers nothing from one call to the next: it goes by the hour,
-- by where people are and by who told them last. Whoever had their last order
-- from the player is left alone, the levy until they are found at work by day.

-- Civil minutes: when each part of the day begins.
local DAWN, DUSK, NIGHT = 360, 1080, 1320
-- What each person of a house eats by day: so many units, every so many ticks.
-- With 0 they eat nothing. They take turns: four who eat every 21600 ticks take
-- a loaf every 5400. House 1 lives on what the mill and the bakery make that
-- day, the others on what they have. A change here holds from the next dawn on.
local MEAL = "bread"
local EATS = {
	{ site = "plot4", units = 1, ticks = 21600 },
	{ site = "plot5", units = 1, ticks = 21600 },
	{ site = "plot6", units = 1, ticks = 21600 },
	{ site = "plot7", units = 1, ticks = 21600 },
	{ site = "plot8", units = 1, ticks = 32400 },
	{ site = "plot9", units = 1, ticks = 32400 },
	{ site = "plot10", units = 1, ticks = 32400 },
	{ site = "plot11", units = 1, ticks = 32400 },
	{ site = "plot12", units = 1, ticks = 21600 },
}
-- Once one of a house went short, each who lives there eats this often.
local HUNGRY = 7200
-- The last meal is this many minutes before dusk.
local LAST = 10
-- Who musters, and where. News calls them until it is this many minutes old:
-- what is told at dawn holds until the night begins.
local LEVY = { "plot4.1", "plot4.3", "plot5.2" }
local GATE = { x = 134, z = -31, within = 10 }
local STALE = 960
-- Who comes at night, from where, through what and how far.
local RAIDERS = "stranger"
-- `within` so many metres they are there. The palisade is further from the
-- hollow than that, so whoever strikes it is not taken for one still there.
local HOLLOW = { x = 108, z = 2, within = 7 }
local SITE, PART = "watch2-b3", "stakes"
-- Where they go once they are through, the far side of the gate, and whom they
-- strike if they see any on the way or there.
local BEYOND = { x = 138, z = -28, within = 10 }
local PREY = { "villager" }
-- Where they go when they are done. Only from the hollow does anyone set out,
-- so whoever is here stays until the next day, whatever is put up again.
local CAMP = { x = 94, z = 12, within = 7 }

-- A tick has steps for few ways: these many blows are ordered in one, and a
-- group of this many is ordered twice. The others are next.
local STRIKERS, WAVE = 4, 8
-- Ticks between two looks at the levy, and at raiders who are not yet there.
local AGAIN = 300

-- The gate that is shut from dusk to dawn while there is news of raiders.
local WATCH = "watch-gate1"

type House = { site: string, units: number, ticks: number }
type Spot = { x: number, z: number, within: number }

local function by_day(minute: number): boolean
	return minute >= DAWN and minute < DUSK
end

local function by_night(minute: number): boolean
	return minute >= NIGHT or minute < DAWN
end

-- Only a meal that is set can be ended, so it is set first.
local function feed(order: Order, house: House, units: number)
	order.set_need(house.site, MEAL, if units > 0 then units else 1, house.ticks)
	if units == 0 then
		order.set_need(house.site, MEAL, 0, house.ticks)
	end
end

local function near(now: { x: number, z: number }, spot: Spot): boolean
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

local function stand_down(order: Order, names: { string })
	if #names > 0 then
		order.group(names, "stand_down")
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

-- Those of the levy who are at work, or those who were called from it, by the
-- player's order or by another.
local function levy(ask: Ask, called: boolean, player: boolean?): { string }
	local names = {}
	for _, id in LEVY do
		local now = ask.person(id)
		-- Once a delivery has ended nobody has work to be off.
		local came = now.off or now.doing == "waiting" and near(now, GATE)
		-- Between deliveries they are at home and have no work to leave.
		if
			not now.fallen
			and came == called
			and now.doing ~= "home"
			and (now.told_by == "player") == (player == true)
		then
			names[#names + 1] = id
		end
	end
	return names
end

-- What the player did to the gate stays until the next dusk or dawn. It is tried
-- again if somebody stood in it.
local function watch(ask: Ask, order: Order, minute: number, time: number)
	local day, gate = by_day(minute), ask.passage(WATCH)
	if not gate or gate.open == day or not (day or told(ask)) then
		return
	end
	local began = (minute - (if day then DAWN else DUSK)) % 1440
	if gate.told_by ~= "player" or time - (gate.since or 0) > began then
		order.gate(WATCH, day)
	end
end

-- What the raiders do is up to a voice of their own. It knows nobody but them:
-- no levy, no news and no place where a villager is.

-- Those who are near a place, or are not, and are not on the way anywhere.
-- With no place everyone. Whom the player told something is left alone.
local function raiders(ask: Ask, at: Spot?, there: boolean?): { string }
	local names = {}
	for _, one in ask.people() do
		local now = ask.person(one.id)
		local stays = at == nil or now.doing ~= "walking" and near(now, at) == there
		if #names < WAVE and not now.fallen and now.told_by ~= "player" and stays then
			names[#names + 1] = one.id
		end
	end
	return names
end

-- Through the breach to the far side of the gate, and at whomever they see.
local function through(order: Order, names: { string })
	go(order, names, BEYOND)
	for _, id in names do
		order.strike(id, PREY)
	end
end

local raid: Voice = {
	kinds = { RAIDERS },
	strike = function(event, ask, order)
		if event.site == SITE and event.part == PART and event.outcome == "breaks" then
			through(order, raiders(ask))
		elseif event.outcome == "falls" and event.by then
			-- That is enough for one night.
			go(order, raiders(ask), CAMP)
		end
	end,
	tick = function(event, ask, order)
		local turn = event.tick % AGAIN == 60
		if not by_night(event.minute) then
			if turn then
				go(order, raiders(ask, HOLLOW, false), HOLLOW)
			end
		elseif ask.part(SITE, PART) then
			for n, id in raiders(ask, HOLLOW, true) do
				if n <= STRIKERS then
					order.strike(id, SITE, PART)
				end
			end
		elseif turn then
			through(order, raiders(ask, HOLLOW, true))
		end
	end,
}

return {
	version = 2,
	-- A civil minute, in a day of 24 minutes at normal speed.
	every = 60,
	unmet_need = function(event, ask, order)
		local request = event.request
		if request and event.coming < event.units then
			order.reorder(request, event.units - event.coming)
		end
		for _, house in EATS do
			if house.site == event.site and event.good == MEAL then
				order.set_need(house.site, MEAL, house.units, HUNGRY)
			end
		end
	end,
	sighting = function(event, ask, order)
		if not by_day(event.minute) and told(ask) then
			go(order, levy(ask, false), GATE)
		end
	end,
	strike = function(event, ask, order)
		if not by_day(event.minute) then
			-- The blows call whom no news has called.
			go(order, levy(ask, false), GATE)
		end
	end,
	tick = function(event, ask, order)
		if event.minute == DAWN or event.minute == DUSK - LAST then
			for _, house in EATS do
				feed(order, house, if event.minute == DAWN then house.units else 0)
			end
		elseif event.minute == DAWN + 2 then
			for _, one in ask.broken() do
				if one.site == SITE and one.part == PART and one.order == nil then
					order.repair(SITE, PART)
				end
			end
		elseif event.tick % AGAIN == 120 then
			watch(ask, order, event.minute, event.time)
		end
		if event.tick % AGAIN == 0 then
			if by_day(event.minute) then
				stand_down(order, levy(ask, true))
				-- Whom the player told something and who is at work again.
				stand_down(order, levy(ask, false, true))
			elseif told(ask) then
				go(order, levy(ask, false), GATE)
			end
		end
	end,
	voices = { raid },
}
