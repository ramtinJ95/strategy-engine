--!strict
-- A siege on the river. By day households eat, and a site that goes short is
-- sent what it lacked. The rule calls nobody to arms: whoever the player sent
-- somewhere, and who holds there, strikes the raiders they see from dusk to
-- dawn, and goes back to that place once they are down or gone. Once something
-- broke that night, those called before it go to the street and strike there.
-- What the player orders after it stands.
-- At night the raiders make for the middle of the street. If they can walk
-- there by any way, through an open gate, a gap or a breach, they go and
-- strike whom they see, also when some of them are at a wall. Only if they
-- have no way in at all do they break the wall that hides it from one of them,
-- and go through once it falls. They stop when half of them lie fallen, or at
-- dawn: then all who stand go back to the hollow, a few at a time. Whenever
-- one of them is struck they all strike back. By day they fight only while
-- they are struck, and whoever strikes for the rule stands down and goes back to
-- work: nobody follows the raiders home.
-- Nobody repairs at night: what is not done by dusk is called off, and what is
-- broken is ordered at dawn. A repair that the player orders after dusk goes on
-- until a villager falls.
-- A script remembers nothing: it goes by the hour, by where people are and by who
-- told them last, and when.

-- Civil minutes.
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
local DEFENDERS = "villager"
local RAIDERS = "stranger"
local STALE = 960
-- Where they go once something broke. That news names no place, so it is the
-- middle of the street, where there is room for MUSTER. Whoever holds so near to
-- it stays, and whoever carries the mark STAY.
local STREET = { x = 136, z = -13, within = 11 }
local MUSTER, STAY = 6, "stay"
-- Where the raiders wait by day, and where they make for at night: the middle
-- of the street. Within so many metres of it they are there. Whoever is sent to
-- the hollow stops within 13 metres of it, so that much counts as home.
local HOLLOW = { x = 108, z = 2, within = 13 }
local AIM = { x = 138, z = -13, within = 20 }
-- Whom they strike if they see any on the way or there.
local PREY = { "villager" }
-- Beaten: once this share of them lies fallen, those who stand go back to the
-- hollow and raid no more. The fallen stay fallen, so they stay beaten.
local BEATEN = 1 / 2

-- A tick has steps for few ways. On one look of a raid they ask one way, and
-- send at most WAVE of them by one order, twice if some cannot go, or one of
-- them strikes a wall; or at most STRIKERS of them join whoever strikes one.
-- The others are next.
local STRIKERS, WAVE = 3, 4
-- Ticks between two looks of either side.
local AGAIN = 300

-- The gate that is shut from dusk to dawn while there is news of raiders.
local WATCH = "watch-gate1"

type House = { site: string, units: number, ticks: number }
type Spot = { x: number, z: number, within: number }

local function by_day(minute: number): boolean
	return minute >= DAWN and minute < DUSK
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

-- One order to all, or to the others if some have no way. Those who have none,
-- and the others.
local function go(order: Order, names: { string }, to: Spot): ({ string }, { string })
	local stuck = {}
	if #names == 0 then
		return stuck, names
	end
	local kept: { [string]: boolean } = {}
	for _, one in order.group(names, "go", to.x, to.z) do
		kept[one.person] = true
		stuck[#stuck + 1] = one.person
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
	return stuck, rest
end

local function told(ask: Ask): boolean
	for _, seen in ask.sightings() do
		if seen.kind == RAIDERS and seen.age <= STALE and not seen.gone then
			return true
		end
	end
	return false
end

type Keep = (Whereabouts, string) -> boolean

-- Those of a kind who stand and whom `keep` takes, by id.
local function standing(ask: Ask, kind: string, keep: Keep, most: number?): { string }
	local names = {}
	for _, one in ask.people() do
		if most and #names >= most then
			break
		end
		if one.kind == kind and not one.fallen and keep(ask.person(one.id), one.id) then
			names[#names + 1] = one.id
		end
	end
	return names
end

-- Who holds where they were sent, and was last told so by the player. Somebody
-- without a job is never off it.
local function holds(now: Whereabouts): boolean
	return now.told_by == "player" and now.doing == "waiting"
end

-- Who strikes whom they see because a rule told them to.
local function stood_to(now: Whereabouts): boolean
	local by = now.told_by
	return now.strikes == true and by ~= nil and by ~= "player"
end

local function stays(ask: Ask, id: string): boolean
	for _, mark in ask.marks(id) do
		if mark == STAY then
			return true
		end
	end
	return false
end

type Now = { minute: number, time: number }

-- When something first broke since dusk, or 0.
local function broke(ask: Ask, now: Now): number
	local first = ask.losses(now.time - (now.minute - DUSK) % 1440).broken[1]
	return if first then first.time else 0
end

-- Who was told before something broke, sees no raider and may go to the street.
local function leaves(ask: Ask, now: Whereabouts, id: string, since: number): boolean
	return (now.told_at or 0) < since
		and (holds(now) or stood_to(now))
		and now.doing == "waiting"
		and now.striking == nil
		and not near(now, STREET)
		and not stays(ask, id)
end

-- From dusk to dawn whoever holds for the player strikes the raiders they see.
local function stand_to(ask: Ask, order: Order, event: Now)
	local since = broke(ask, event)
	local here = standing(ask, DEFENDERS, function(now, id)
		return holds(now) and not leaves(ask, now, id, since)
	end)
	for _, id in here do
		order.strike(id, { RAIDERS })
	end
end

-- Each goes once, for then they were told since. If they have no way the player
-- hears it once, and they go as soon as the first of them has one.
local function meet(ask: Ask, order: Order, event: Now)
	local since = broke(ask, event)
	local news = event.time - since <= AGAIN / 60
	local called = standing(ask, DEFENDERS, function(now, id)
		return leaves(ask, now, id, since)
	end, if news then MUSTER else MUSTER - 2)
	if news or called[1] and ask.way(called[1], STREET.x, STREET.z).metres then
		local _, gone = go(order, called, STREET)
		for _, id in gone do
			order.strike(id, { RAIDERS })
		end
	end
end

-- What the player did to the gate stays until the next dusk or dawn. It is tried
-- again if somebody stood in it. Whether it was told to turn.
local function watch(ask: Ask, order: Order, now: Now): boolean
	local day, gate = by_day(now.minute), ask.passage(WATCH)
	if not gate or gate.open == day or not (day or told(ask)) then
		return false
	end
	local began = (now.minute - (if day then DAWN else DUSK)) % 1440
	if gate.told_by == "player" and now.time - (gate.since or 0) <= began then
		return false
	end
	order.gate(WATCH, day)
	return true
end

-- The work of a builder who falls goes to the next one, who would walk to the
-- same raiders. So it is called off.
local function leave(ask: Ask, order: Order)
	for _, work in ask.works() do
		if work.kind == "repair" and not work.over then
			order.call_off(work.id)
		end
	end
end

-- What the raiders do is up to a voice of their own, which knows nobody but them
-- and no news. Whom the player told anything is left alone.

local function band(ask: Ask, keep: Keep, most: number?): { string }
	return standing(ask, RAIDERS, function(now, id)
		return now.told_by ~= "player" and keep(now, id)
	end, most)
end

-- Who stands anywhere but at the hollow, and is not on the way there.
local function out(now: Whereabouts): boolean
	return now.doing ~= "walking" and not near(now, HOLLOW)
end

-- From dawn, and once they are beaten: whoever strikes, and whoever is out and
-- in no group. Who was told to hold for want of a way back is in one.
local function astray(now: Whereabouts): boolean
	return now.strikes == true or (now.group == nil and out(now))
end

local function held(now: Whereabouts): boolean
	return now.group ~= nil and not now.strikes and out(now)
end

-- Who waits for what to do at night: not on the way and striking at nothing.
-- Whoever looks out for somebody at the aim and sees nobody is there.
local function waits(now: Whereabouts): boolean
	return now.doing ~= "walking" and now.striking == nil and not (now.strikes and near(now, AIM))
end

local function breaks(now: Whereabouts): boolean
	local aim = now.striking
	return aim ~= nil and aim.part ~= nil
end

-- Who is in, or on the way: told to strike whom they see.
local function inside(now: Whereabouts): boolean
	return now.strikes == true and not breaks(now)
end

local function going(now: Whereabouts): boolean
	return near(now, AIM) or (inside(now) and now.doing == "walking")
end

local function beaten(ask: Ask): boolean
	local fallen, all = 0, 0
	for _, one in ask.people() do
		if one.kind == RAIDERS then
			all += 1
			fallen += if one.fallen then 1 else 0
		end
	end
	return fallen > 0 and fallen >= BEATEN * all
end

local function ours(ask: Ask, id: string?): boolean
	for _, one in ask.people() do
		if one.id == id and one.kind == RAIDERS then
			return true
		end
	end
	return false
end

local function through(order: Order, names: { string })
	go(order, names, AIM)
	for _, id in names do
		order.strike(id, PREY)
	end
end

-- The first of them from whom something hides the aim that they can break:
-- who, what it is, and the part of it that the rest of it stands on.
local function wall(ask: Ask, names: { string }): (string?, string?, string?)
	for _, id in names do
		local seen = ask.sight(id, AIM.x, AIM.z)
		local site = seen.behind
		if seen.look == "hidden" and site then
			for _, piece in ask.parts(site) do
				if #piece.on == 0 then
					return id, site, piece.part
				end
			end
		end
	end
	return nil, nil, nil
end

local function open(ask: Ask, id: string): boolean
	return near(ask.person(id), AIM) or ask.way(id, AIM.x, AIM.z).metres ~= nil
end

-- The first of them who waits, or else who strikes a wall, looks for a way to
-- the aim: with one they go there, those at a wall too. With none, whoever
-- waits joins whoever of them strikes a wall, at the same part, or the first
-- of them who sees a wall strikes it.
local function night(ask: Ask, order: Order)
	local waiting = band(ask, waits, WAVE)
	local eye = band(ask, breaks, 1)[1]
	local first = waiting[1] or eye
	if first == nil then
		return
	elseif open(ask, first) then
		if #waiting < WAVE then
			for _, id in band(ask, breaks, WAVE - #waiting) do
				waiting[#waiting + 1] = id
			end
		end
		through(order, waiting)
		return
	elseif #band(ask, going, 1) > 0 then
		-- Some of them are in or on the way: what is short is room at the aim,
		-- not a way. Whoever waits strikes whom they see where they stand, once.
		for _, id in waiting do
			if not ask.person(id).strikes then
				order.strike(id, PREY)
			end
		end
		return
	end
	local aim = if eye then ask.person(eye).striking else nil
	if aim and aim.site and aim.part then
		for _, id in band(ask, waits, STRIKERS) do
			order.strike(id, aim.site, aim.part)
		end
	else
		local who, site, part = wall(ask, waiting)
		if who and site and part then
			order.strike(who, site, part)
		end
	end
end

-- Back to the hollow, a few at a time, which ends a strike, a chase or a walk.
-- Whoever cannot go holds where they stand. When all who are sent can go, one
-- of those who hold goes too, once they have a way: nobody is told in vain.
local function home(ask: Ask, order: Order)
	local stuck = go(order, band(ask, astray, WAVE), HOLLOW)
	if #stuck > 0 then
		order.group(stuck, "hold")
		return
	end
	local one = band(ask, held, 1)[1]
	if one and ask.way(one, HOLLOW.x, HOLLOW.z).metres ~= nil then
		go(order, { one }, HOLLOW)
	end
end

local raid: Voice = {
	kinds = { RAIDERS },
	strike = function(event, ask, order)
		if ours(ask, event.person) then
			local calm = band(ask, function(now)
				return not inside(now)
			end)
			for _, id in calm do
				order.strike(id, PREY)
			end
		end
	end,
	-- At dawn, and at every look by day or once they are beaten, those who are
	-- out go back. At night they look twice for what to do.
	tick = function(event, ask, order)
		local look = event.tick % AGAIN
		if event.minute == DAWN then
			home(ask, order)
		elseif look ~= 60 and look ~= 180 then
			return
		elseif event.minute >= DAWN and event.minute < NIGHT or beaten(ask) then
			if look == 60 then
				home(ask, order)
			end
		else
			night(ask, order)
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
			stand_to(ask, order, event)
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
			-- Right after the raiders' look, or their notice would hide this one. A
			-- look that turns the gate has no steps left for it.
			if not watch(ask, order, event) and not by_day(event.minute) then
				meet(ask, order, event)
			end
		end
		if event.tick % AGAIN == 0 then
			if not by_day(event.minute) then
				stand_to(ask, order, event)
			else
				-- Once: who stood down strikes nobody.
				local back = standing(ask, DEFENDERS, stood_to)
				if #back > 0 then
					order.group(back, "stand_down")
				end
			end
		end
	end,
	voices = { raid },
}
