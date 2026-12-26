--!strict
-- A siege on the river. By day households eat, and a site that goes short is
-- sent what it lacked. The rule calls nobody to arms: whoever the player sent
-- somewhere, and who holds there, strikes the raiders they see from dusk to
-- dawn, and goes back to that place once they are down or gone.
-- At night the raiders leave the hollow, break one part of the palisade, pass
-- the breach and strike whom they see for as long as they stand. Whenever one
-- of them is struck they all strike back. By day they fight only while they
-- are struck: at dawn and at every look after, whoever has an order to strike
-- goes back to the hollow. Whoever held for the rule goes back to their work
-- at dawn.
-- Nobody repairs at night: what is not done by dusk is called off, and what is
-- broken is ordered at dawn. A repair that the player orders after dusk goes on
-- until a villager falls.
-- A script remembers nothing from one call to the next: it goes by the hour,
-- by where people are and by who told them last.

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
-- Who holds for the player, and whom they strike. News of raiders holds until
-- it is this many minutes old: what is told at dawn holds until the night.
local DEFENDERS = { "villager" }
local RAIDERS = "stranger"
local STALE = 960
-- `within` so many metres they are there. The palisade is further from the
-- hollow than that, so whoever strikes it is not taken for one still there.
local HOLLOW = { x = 108, z = 2, within = 7 }
local SITE, PART = "watch2-b3", "stakes"
-- Where they go once they are through, the far side of the gate, and whom they
-- strike if they see any on the way or there.
local BEYOND = { x = 138, z = -28, within = 10 }
local PREY = { "villager" }

-- A tick has steps for few ways: these many blows are ordered in one, and a
-- group of this many is ordered twice. The others are next.
local STRIKERS, WAVE = 4, 8
-- Ticks between two looks at who holds, and at raiders who are not yet there.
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

local function one_of(kinds: { string }, kind: string): boolean
	for _, one in kinds do
		if one == kind then
			return true
		end
	end
	return false
end

-- The houses where somebody is left to eat. Elsewhere no meal can be ended, and
-- that one refused order would drop those of all the others.
local function eating(ask: Ask): { House }
	local left: { [string]: boolean } = {}
	for _, one in ask.people() do
		if one.home and not one.fallen then
			left[one.home] = true
		end
	end
	local houses = {}
	for _, house in EATS do
		if left[house.site] then
			houses[#houses + 1] = house
		end
	end
	return houses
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

local function told(ask: Ask): boolean
	for _, seen in ask.sightings() do
		if seen.kind == RAIDERS and seen.age <= STALE and not seen.gone then
			return true
		end
	end
	return false
end

-- Those who hold where they were sent, and were last told so by the player, or
-- by this rule. Somebody without a job is never off it.
local function holding(ask: Ask, player: boolean): { string }
	local names = {}
	for _, one in ask.people() do
		if one_of(DEFENDERS, one.kind) then
			local now = ask.person(one.id)
			local by = now.told_by
			local mine = if player then by == "player" else by ~= nil and by ~= "player"
			if mine and not now.fallen and now.doing == "waiting" then
				names[#names + 1] = one.id
			end
		end
	end
	return names
end

-- From dusk to dawn whoever holds for the player strikes the raiders they see.
local function stand_to(ask: Ask, order: Order)
	for _, id in holding(ask, true) do
		order.strike(id, { RAIDERS })
	end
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

-- The work of a builder who falls goes to the next one, who would walk to the
-- same raiders. So it is called off, at dusk and whenever a villager falls.
local function leave(ask: Ask, order: Order)
	for _, work in ask.works() do
		if work.kind == "repair" and not work.over then
			order.call_off(work.id)
		end
	end
end

-- What the raiders do is up to a voice of their own. It knows nobody but them:
-- no defenders, no news and no place where a villager is.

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

-- Whether somebody is one of them, standing or not.
local function ours(ask: Ask, id: string?): boolean
	for _, one in ask.people() do
		if one.id == id and one.kind == RAIDERS then
			return true
		end
	end
	return false
end

-- Through the breach to the far side of the gate, and at whomever they see for
-- as long as they stand.
local function through(order: Order, names: { string })
	go(order, names, BEYOND)
	for _, id in names do
		order.strike(id, PREY)
	end
end

-- Whoever has an order to strike goes back to the hollow, which ends it, also
-- from a chase. Whoever has none is home or on the way, and is told nothing.
local function home(ask: Ask, order: Order)
	local roused = {}
	for _, id in raiders(ask) do
		if ask.person(id).strikes then
			roused[#roused + 1] = id
		end
	end
	go(order, roused, HOLLOW)
end

local raid: Voice = {
	kinds = { RAIDERS },
	strike = function(event, ask, order)
		if event.site == SITE and event.part == PART and event.outcome == "breaks" then
			-- Only their own breach lets them through.
			if ours(ask, event.by) then
				through(order, raiders(ask))
			end
		elseif ours(ask, event.person) then
			-- One of them is struck: at any hour they all strike whom they see.
			for _, id in raiders(ask) do
				order.strike(id, PREY)
			end
		end
	end,
	tick = function(event, ask, order)
		local turn = event.tick % AGAIN == 60
		if not by_night(event.minute) then
			if event.minute == DAWN or turn then
				home(ask, order)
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
	strike = function(event, ask, order)
		if not by_day(event.minute) then
			stand_to(ask, order)
			if event.outcome == "falls" and not ours(ask, event.person) then
				leave(ask, order)
			end
		end
	end,
	tick = function(event, ask, order)
		if event.minute == DAWN or event.minute == DUSK - LAST then
			for _, house in eating(ask) do
				feed(order, house, if event.minute == DAWN then house.units else 0)
			end
		elseif event.minute == DUSK then
			leave(ask, order)
		elseif event.minute == DAWN + 2 then
			for _, one in ask.broken() do
				if one.order == nil then
					order.repair(one.site, one.part)
				end
			end
		elseif event.tick % AGAIN == 120 then
			watch(ask, order, event.minute, event.time)
		end
		if event.tick % AGAIN == 0 then
			if not by_day(event.minute) then
				stand_to(ask, order)
			else
				local back = holding(ask, false)
				if #back > 0 then
					order.group(back, "stand_down")
				end
			end
		end
	end,
	voices = { raid },
}
