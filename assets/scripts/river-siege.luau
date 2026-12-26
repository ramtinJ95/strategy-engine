--!strict
-- A siege on the river. By day households eat, and a site that goes short is
-- sent what it lacked. The rule calls nobody to arms: whoever the player sent
-- somewhere, and who holds there, strikes the raiders they see from dusk to
-- dawn, and goes back to that place once they are down or gone.
-- At night the raiders make for the middle of the street. If they can walk
-- there by any way, through an open gate, a gap or a breach, they go and
-- strike whom they see, also when some of them are at a wall. Only if they
-- have no way in at all do they break the wall that hides it from one of them,
-- and go through once it falls. In the street, whoever sees nobody to strike
-- breaks the building that they see nearest, the part most of it rests on first,
-- and comes back to look again once it falls. With none in sight they go home.
-- They stop when half of them lie fallen, or at
-- dawn: then all who stand go back to the hollow, a few at a time. Whenever
-- one of them is struck they all strike back. By day they fight only while
-- they are struck. By day whoever strikes for the rule stands down and
-- goes back to their work, also one who chases: nobody follows the raiders
-- home.
-- Nobody repairs at night: what is not done by dusk is called off, and what is
-- broken is ordered from dawn on, two at a look. A repair that the player orders after dusk goes on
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

-- One order to all of them, or to the others if some have no way. Those who
-- have none.
local function go(order: Order, names: { string }, to: Spot): { string }
	local stuck = {}
	if #names == 0 then
		return stuck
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
	return stuck
end

local function told(ask: Ask): boolean
	for _, seen in ask.sightings() do
		if seen.kind == RAIDERS and seen.age <= STALE and not seen.gone then
			return true
		end
	end
	return false
end

-- Defenders who stand and whom `keep` takes, by id.
local function defenders(ask: Ask, keep: (Whereabouts) -> boolean): { string }
	local names = {}
	for _, one in ask.people() do
		if one_of(DEFENDERS, one.kind) and not one.fallen and keep(ask.person(one.id)) then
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

-- Who strikes whom they see because a rule told them to: where they hold, on
-- the way or in a chase.
local function stood_to(now: Whereabouts): boolean
	local by = now.told_by
	return now.strikes == true and by ~= nil and by ~= "player"
end

-- From dusk to dawn whoever holds for the player strikes the raiders they see.
local function stand_to(ask: Ask, order: Order)
	for _, id in defenders(ask, holds) do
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

-- What is broken is ordered from dawn on, two at a look, for two orders for
-- work fit in a tick, and one part of a building at a time, for the goods of
-- one take the room beside it. After dawn only on a look after one was ordered
-- or finished: one that was refused is tried again once something changed.
local function mend(ask: Ask, order: Order, dawn: boolean, tick: number)
	local open: { [string]: boolean } = {}
	for _, one in ask.broken() do
		open[one.site] = open[one.site] or one.order ~= nil
	end
	for _, work in ask.works() do
		dawn = dawn or work.kind == "repair" and (tick - work.ordered < AGAIN or tick - (work.over or 0) < AGAIN)
	end
	local left = if dawn then 2 else 0
	for _, one in ask.broken() do
		if left > 0 and not open[one.site] then
			order.repair(one.site, one.part)
			open[one.site], left = true, left - 1
		end
	end
end

-- What the raiders do is up to a voice of their own. It knows nobody but them:
-- no defenders, no news and no place where a villager is. It knows where they
-- stand, which way they can go and what they see.

-- Those of them who stand and whom the player told nothing, by id, that `keep`
-- takes: as many as `most`, or all.
local function band(ask: Ask, keep: (Whereabouts) -> boolean, most: number?): { string }
	local names = {}
	for _, one in ask.people() do
		if most and #names >= most then
			break
		end
		if one.kind == RAIDERS and not one.fallen then
			local now = ask.person(one.id)
			if now.told_by ~= "player" and keep(now) then
				names[#names + 1] = one.id
			end
		end
	end
	return names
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

-- Who was told to hold for want of a way back.
local function held(now: Whereabouts): boolean
	return now.group ~= nil and not now.strikes and out(now)
end

-- Who waits for what to do at night: not on the way and striking at nothing.
-- Whoever looks out for somebody at the aim and sees nobody is there.
local function waits(now: Whereabouts): boolean
	return now.doing ~= "walking" and now.striking == nil and not (now.strikes and near(now, AIM))
end

-- Who strikes a part of a site.
local function breaks(now: Whereabouts): boolean
	local aim = now.striking
	return aim ~= nil and aim.part ~= nil
end

-- Who is in, or on the way: told to strike whom they see.
local function inside(now: Whereabouts): boolean
	return now.strikes == true and not breaks(now)
end

-- Who is not yet told to strike whom they see.
local function calm(now: Whereabouts): boolean
	return not inside(now)
end

-- Who is at the aim, or on the way in to strike whom they see.
local function going(now: Whereabouts): boolean
	return near(now, AIM) or (inside(now) and now.doing == "walking")
end

-- Whether half of them lie fallen.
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

-- Whether somebody is one of them, standing or not.
local function ours(ask: Ask, id: string?): boolean
	for _, one in ask.people() do
		if one.id == id and one.kind == RAIDERS then
			return true
		end
	end
	return false
end

-- To the aim, whoever is not there yet, and at whomever they see for as long
-- as they stand.
local function through(ask: Ask, order: Order, names: { string })
	local away = {}
	for _, id in names do
		if not near(ask.person(id), AIM) then
			away[#away + 1] = id
		end
	end
	go(order, away, AIM)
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

-- Whether one of them is at the aim, or can walk there by any way, however
-- long. Only with no way at all do they break in.
local function open(ask: Ask, id: string): boolean
	return near(ask.person(id), AIM) or ask.way(id, AIM.x, AIM.z).metres ~= nil
end

-- Who is in the street and sees nobody to strike.
local function there(now: Whereabouts): boolean
	return now.strikes == true and now.striking == nil and now.doing ~= "walking" and near(now, AIM)
end

-- Of a building, the part that most of its other parts rest on, while one does.
local function keystone(ask: Ask, site: string): string?
	local pieces = ask.parts(site)
	local best, most = nil, 0
	for _, piece in pieces do
		local held = 0
		for _, other in pieces do
			for _, on in other.on do
				held += if on == piece.part then 1 else 0
			end
		end
		if held > most then
			best, most = piece.part, held
		end
	end
	return best
end

-- What one of them sees nearest: the building that most of eight looks round,
-- ROUND metres out, meet, and its part to break. Nil with none in sight. Not
-- `but`, where none of them finds room.
local ROUND = 15
local AROUND = { { 1, 0 }, { 0.7, 0.7 }, { 0, 1 }, { -0.7, 0.7 }, { -1, 0 }, { -0.7, -0.7 }, { 0, -1 }, { 0.7, -0.7 } }
local function nearest(ask: Ask, id: string, but: string?): (string?, string?)
	local now = ask.person(id)
	local met: { [string]: number } = {}
	local stones: { [string]: string | false } = {}
	local site, part, most = nil, nil, 0
	for _, way in AROUND do
		local one = ask.sight(id, now.x + ROUND * way[1], now.z + ROUND * way[2]).behind
		if one and one ~= but then
			if stones[one] == nil then
				stones[one] = (if ask.building(one) then keystone(ask, one) else nil) or false
			end
			local stone = stones[one]
			if stone then
				met[one] = (met[one] or 0) + 1
				if met[one] > most then
					site, part, most = one, stone, met[one]
				end
			end
		end
	end
	return site, part
end

-- In the street, whoever sees nobody joins whoever of them breaks a building
-- and finds room in reach of it, and so does whoever waits at another. With
-- none who finds room, the first of them looks round and breaks what they see
-- nearest, not where they wait, and the others join at the next look. With
-- nothing in sight they go home.
-- Else the first of them who waits, or else who strikes a wall, looks for a way to
-- the aim: with one they go there, those at a wall too. With none, whoever
-- waits joins whoever of them strikes a wall, at the same part, or the first
-- of them who sees a wall strikes it.
local function night(ask: Ask, order: Order)
	local function wrecks(now: Whereabouts): boolean
		local aim = now.striking
		return aim ~= nil and aim.site ~= nil and aim.part ~= nil and ask.building(aim.site)
	end
	local idle, busy = band(ask, there, STRIKERS), band(ask, wrecks, STRIKERS)
	local site, part, full = nil, nil, nil
	local waiting: { [string]: string } = {}
	for _, id in busy do
		local aim = ask.person(id).striking
		if aim and aim.waits and aim.site then
			full, waiting[id] = full or aim.site, aim.site
		elseif aim and not site then
			site, part = aim.site, aim.part
		end
	end
	for _, id in busy do
		if waiting[id] and waiting[id] ~= site and #idle < STRIKERS then
			idle[#idle + 1] = id
		end
	end
	if idle[1] and site and part then
		for _, id in idle do
			order.strike(id, site, part)
		end
		return
	elseif idle[1] then
		local seen, stone = nearest(ask, idle[1], full)
		if seen and stone then
			order.strike(idle[1], seen, stone)
		else
			go(order, idle, HOLLOW)
		end
		return
	end
	local function breaks_in(now: Whereabouts): boolean
		return breaks(now) and not wrecks(now)
	end
	local waiting = band(ask, waits, WAVE)
	local eye = band(ask, breaks_in, 1)[1]
	local first = waiting[1] or eye
	if first == nil then
		return
	elseif open(ask, first) then
		if #waiting < WAVE then
			for _, id in band(ask, breaks_in, WAVE - #waiting) do
				waiting[#waiting + 1] = id
			end
		end
		through(ask, order, waiting)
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
		-- One of them is struck: at any hour they all strike whom they see.
		if ours(ask, event.person) then
			for _, id in band(ask, calm) do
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
		elseif not by_night(event.minute) or beaten(ask) then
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
		elseif event.minute == DAWN + 2 or by_day(event.minute) and event.tick % AGAIN == 180 then
			mend(ask, order, event.minute == DAWN + 2, event.tick)
		elseif event.tick % AGAIN == 120 then
			watch(ask, order, event.minute, event.time)
		end
		if event.tick % AGAIN == 0 then
			if not by_day(event.minute) then
				stand_to(ask, order)
			else
				-- One order: once stood down they strike nobody, and nobody
				-- tells them again.
				local back = defenders(ask, stood_to)
				if #back > 0 then
					order.group(back, "stand_down")
				end
			end
		end
	end,
	voices = { raid },
}
