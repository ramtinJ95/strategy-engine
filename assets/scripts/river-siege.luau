--!strict
-- A siege on the river. By day households eat, and a site that goes short is
-- sent what it lacked. The rule calls nobody to arms: whoever the player sent
-- somewhere, and who holds there, strikes the raiders they see from dusk to
-- dawn, and goes back to that place after. Once something breaks in the raiders'
-- hours, all who were called before it go to the street and strike there. What
-- the player orders after it stands.
-- At night the raiders make for the middle of the street. If they can walk
-- there by any way they go and strike whom they see. Only with no way in at all
-- do they break the wall that hides it from one of them, and go through once it
-- falls. In the street, whoever sees nobody breaks the building they see
-- nearest, the part most of it rests on first. They stop when half of them lie
-- fallen, or at dawn: then all who stand go back to the hollow. Whenever one of
-- them is struck they all strike back. By day they fight only while they are
-- struck, and nobody follows them home.
-- Nobody repairs at night: what is not done by dusk is called off, and what is
-- broken is ordered from dawn on, one at a look. A repair that the player
-- orders after dusk goes on until a villager falls.

-- Civil minutes.
local DAWN, DUSK, NIGHT = 360, 1080, 1320
-- What each person of a house eats by day: so many units, every so many ticks.
-- With 0 they eat nothing. They take turns: four who eat every 21600 ticks take
-- a loaf every 5400. House 1 lives on what is baked that day, the others on what
-- they have. A change here holds from the next dawn on.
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
-- middle of the street. Whoever holds so near to it stays, and whoever carries
-- the mark STAY. MUSTER go by one order, and only CROWD in all, or whoever chased
-- finds no room to come back to. The next go as some fall.
local STREET = { x = 136, z = -13, within = 11 }
local MUSTER, CROWD, STAY = 6, 12, "stay"
-- Where the raiders wait by day, and where they make for at night. Within so many
-- metres of it they are there.
local HOLLOW = { x = 108, z = 2, within = 13 }
local AIM = { x = 138, z = -13, within = 20 }
-- Who sees nothing to break looks again from where they make for: whoever of
-- them stands nearest it, within so many metres, as others crowd round it.
local MIDDLE = { x = AIM.x, z = AIM.z, within = 3 }
-- Whom they strike if they see any on the way or there.
local PREY = { "villager" }
-- Once this share of them lies fallen, those who stand go back and raid no more.
local BEATEN = 1 / 2

-- A tick has steps for few ways. On one look of a raid they ask one way, and
-- send at most WAVE of them by one order, twice if some cannot go, or at most
-- STRIKERS of them strike a wall. The others are next.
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

local function calm(minute: number): boolean
	return minute >= DAWN and minute < NIGHT
end

-- The houses where somebody is left to eat. Elsewhere no meal can be ended.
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

-- Only a meal that is set can be ended.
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

-- One order to all, or to the others if some have no way. Both of them.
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

-- Who holds where they were sent, and was last told so by the player.
local function holds(now: Whereabouts): boolean
	return now.told_by == "player" and now.doing == "waiting"
end

-- Who strikes for a rule.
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

-- What was lost since the raiders' hour, and when something first broke. Neither
-- by day or evening: no news says who broke a part, and then it is no attack.
local function lost(ask: Ask, now: Now): (number, Losses)
	local since = if calm(now.minute) then -1 else (now.minute - NIGHT) % 1440
	local all = ask.losses(now.time - since)
	return if all.broken[1] then all.broken[1].time else 0, all
end

-- Whether raiders stand, for all it knows: none fell yet that night, somebody
-- sees one, or one of the village fell since the last look.
local function stand(ask: Ask, now: Now, all: Losses): boolean
	local down = false
	for _, one in all.fallen do
		if one.kind ~= RAIDERS and now.time - one.time <= AGAIN / 60 then
			return true
		end
		down = down or one.kind == RAIDERS
	end
	return not down or #standing(ask, DEFENDERS, function(one)
		return one.striking ~= nil
	end, 1) > 0
end

-- Who was called before something broke, sees no raider and may go to the street.
-- Also who is on the way or has none: they would walk out through the breach.
local function leaves(ask: Ask, now: Whereabouts, id: string, since: number): boolean
	if (now.told_at or 0) >= since or now.striking or stays(ask, id) then
		return false
	elseif now.doing == "waiting" then
		return (holds(now) or stood_to(now)) and not near(now, STREET)
	end
	return now.told_by == "player"
		and now.group ~= nil
		and (now.doing == "walking" or now.doing == "stopped")
end

-- From dusk to dawn whoever holds for the player strikes the raiders they see.
local function stand_to(ask: Ask, order: Order, event: Now)
	local since = lost(ask, event)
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
	local since, all = lost(ask, event)
	if since == 0 or not stand(ask, event, all) then
		return
	end
	local news = event.time - since <= AGAIN / 60
	local wave = if news then MUSTER else MUSTER - 2
	local room = CROWD - #standing(ask, DEFENDERS, function(now)
		return now.strikes == true
			and (near(now, STREET) or now.doing == "walking" or now.striking ~= nil)
	end)
	local called = standing(ask, DEFENDERS, function(now, id)
		return leaves(ask, now, id, since)
	end, if room < wave then room else wave)
	if news or called[1] and ask.way(called[1], STREET.x, STREET.z).metres then
		local _, gone = go(order, called, STREET)
		for _, id in gone do
			order.strike(id, { RAIDERS })
		end
	end
end

-- What the player did to the gate stays until the next dusk or dawn. Whether it
-- was told to turn.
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

-- Nobody works where raiders strike: from dusk on, what was ordered before it is
-- called off, and once one of the village falls, what was ordered before that,
-- or the next builder would walk to the same raiders. Each takes a search, so a
-- few at a look, and the rest at the next.
local OFF = 3
local function leave(ask: Ask, order: Order, tick: number, now: Now)
	local since = (now.minute - DUSK) % 1440
	local before = tick - since * 60
	for _, one in ask.losses(now.time - since).fallen do
		local fell = tick - (now.time - one.time) * 60
		if one.kind ~= RAIDERS and fell > before then
			before = fell
		end
	end
	local left = OFF
	for _, work in ask.works() do
		if left > 0 and work.kind == "repair" and not work.over and work.ordered <= before then
			order.call_off(work.id)
			left -= 1
		end
	end
end

-- What is broken is ordered by day, one at a look, walls first, then buildings.
-- One part of a site at a time, for the goods of one take the room beside it,
-- and each part once a day, so what the player calls off stays off. Each look
-- since something last changed (the minute after dawn, when the meals are set,
-- or a repair ordered or over) tries the next that is due: one that is refused
-- holds up no other, and is tried again once something changed.
local function mend(ask: Ask, order: Order, tick: number, minute: number)
	local today = tick - (minute - DAWN) % 1440 * 60
	local changed = today + 60
	local done: { [string]: boolean } = {}
	for _, work in ask.works() do
		if work.kind == "repair" then
			for _, at in { work.ordered, work.over or 0 } do
				changed = if at > changed and at <= tick then at else changed
			end
			local key = work.site .. "/" .. (work.part or "")
			done[key] = done[key] or work.ordered >= today
		end
	end
	local broken = ask.broken()
	local open: { [string]: boolean } = {}
	for _, one in broken do
		open[one.site] = open[one.site] or one.order ~= nil
	end
	local due: { Broken } = {}
	for _, walls in { true, false } do
		for _, one in broken do
			if not open[one.site] and not done[one.site .. "/" .. one.part] and ask.building(one.site) ~= walls then
				due[#due + 1] = one
				open[one.site] = true
			end
		end
	end
	local one = due[(tick - changed + AGAIN - 1) // AGAIN]
	if one then
		order.repair(one.site, one.part)
	end
end

-- The raiders have a voice of their own, which knows nobody but them and no news.
-- Whom the player told anything is left alone.

type One = { id: string, now: Whereabouts }

-- Each of them who stands and whom the player told nothing, as they are now. A
-- look reads them once: what grows with their number is one look at each, and
-- never a search or an order.
local function roster(ask: Ask): { One }
	local all: { One } = {}
	for _, one in ask.people() do
		if one.kind == RAIDERS and not one.fallen then
			local now = ask.person(one.id)
			if now.told_by ~= "player" then
				all[#all + 1] = { id = one.id, now = now }
			end
		end
	end
	return all
end

local function band(all: { One }, keep: (Whereabouts) -> boolean, most: number?): { string }
	local names = {}
	for _, one in all do
		if most and #names >= most then
			break
		end
		if keep(one.now) then
			names[#names + 1] = one.id
		end
	end
	return names
end

local function out(now: Whereabouts): boolean
	return now.doing ~= "walking" and not near(now, HOLLOW)
end

-- Whoever strikes, and whoever is out and in no group: who was told to hold for
-- want of a way back is in one.
local function astray(now: Whereabouts): boolean
	return now.strikes == true or (now.group == nil and out(now))
end

local function held(now: Whereabouts): boolean
	return now.group ~= nil and not now.strikes and out(now)
end

-- Who waits for what to do at night. Whoever looks out at the aim is there.
local function free(now: Whereabouts): boolean
	return now.doing ~= "walking" and now.striking == nil and not (now.strikes and near(now, AIM))
end

local function breaks(now: Whereabouts): boolean
	local aim = now.striking
	return aim ~= nil and aim.part ~= nil
end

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

-- To the aim, whoever is not there yet, and at whomever they see for as long
-- as they stand.
local function through(order: Order, of: { [string]: Whereabouts }, names: { string })
	local away = {}
	for _, id in names do
		if not near(of[id], AIM) then
			away[#away + 1] = id
		end
	end
	go(order, away, AIM)
	for _, id in names do
		order.strike(id, PREY)
	end
end

-- The first of them from whom something hides the aim that they can break: who,
-- what, and the part that the rest of it stands on.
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

local function open(ask: Ask, id: string, now: Whereabouts): boolean
	return near(now, AIM) or ask.way(id, AIM.x, AIM.z).metres ~= nil
end

-- Who strikes at sight by the aim, stands and sees nobody to strike.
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

-- What one of them sees within ROUND metres to break, and its part: of the
-- buildings none in `skip`, the one that hides the most of that ground.
local ROUND = 15
local function nearest(ask: Ask, id: string, skip: { [string]: boolean }): (string?, string?)
	for _, one in ask.seen(id, ROUND) do
		if not skip[one] and ask.building(one) then
			local part = keystone(ask, one)
			if part then
				return one, part
			end
		end
	end
	return nil, nil
end

-- Inside, whoever sees nobody to strike breaks, all of them at once, one part
-- of the building that the one of them nearest the aim sees nearest, stands
-- whole and none of them breaks. Once it is down they go back to looking out,
-- at the aim if they came by it. Who finds no room at theirs does the same. Who
-- sees nothing goes to the aim to look from there. There they wait while others
-- of them break, and with nothing in sight once none does, home for the night.
-- The first who waits, or else who strikes a wall, looks for a way to the aim:
-- with one they go, those at a wall too. With none, whoever waits joins whoever
-- strikes a wall, or the first who sees one strikes it.
local function night(ask: Ask, order: Order, tonight: number, all: { One })
	local of: { [string]: Whereabouts } = {}
	for _, one in all do
		of[one.id] = one.now
	end
	local houses: { [string]: boolean } = {}
	local function wrecks(now: Whereabouts): boolean
		local aim = now.striking
		local site = if aim and aim.part then aim.site else nil
		if site and houses[site] == nil then
			houses[site] = ask.building(site)
		end
		return site ~= nil and houses[site] == true
	end
	local idle, busy = band(all, there, STRIKERS), band(all, wrecks)
	local skip: { [string]: boolean } = {}
	local full: { [string]: boolean } = {}
	local aims: { Striking } = {}
	for n, id in busy do
		local aim = of[id].striking :: Striking
		local site = aim.site :: string
		aims[n], skip[site], full[site] = aim, true, full[site] ~= false and aim.waits
	end
	local breaking = false
	for n, id in busy do
		if not full[aims[n].site :: string] then
			breaking = true
		elseif #idle < STRIKERS then
			idle[#idle + 1] = id
		end
	end
	local eye: string?, far = nil, 0
	for _, id in idle do
		local now = of[id]
		local x, z = now.x - MIDDLE.x, now.z - MIDDLE.z
		if eye == nil or x * x + z * z < far then
			eye, far = id, x * x + z * z
		end
	end
	local middle = far <= MIDDLE.within * MIDDLE.within
	if eye and middle and breaking then
		return
	elseif eye then
		for _, one in ask.broken() do
			skip[one.site] = true
		end
		local site, part = nearest(ask, eye, skip)
		if site and part then
			for _, id in idle do
				order.strike(id, site, part)
			end
		elseif middle then
			go(order, idle, HOLLOW)
		else
			go(order, idle, AIM)
			for _, id in idle do
				order.strike(id, PREY)
			end
		end
		return
	end
	-- Who went home tonight stays there. Who was sent on to the aim and stands
	-- there still for want of a way still strikes, and waits.
	local function waits(now: Whereabouts): boolean
		local home = now.group ~= nil and not now.strikes and near(now, HOLLOW)
		return free(now) and not (home and (now.told_at or 0) >= tonight)
	end
	local function breaks_in(now: Whereabouts): boolean
		return breaks(now) and not wrecks(now)
	end
	local waiting = band(all, waits, WAVE)
	local eye = band(all, breaks_in, 1)[1]
	local first = waiting[1] or eye
	if first == nil then
		return
	elseif open(ask, first, of[first]) then
		if #waiting < WAVE then
			for _, id in band(all, breaks_in, WAVE - #waiting) do
				waiting[#waiting + 1] = id
			end
		end
		through(order, of, waiting)
		return
	elseif #band(all, going, 1) > 0 then
		-- Some are in or on the way: room is short there, not a way. Whoever waits
		-- strikes whom they see where they stand, once.
		for _, id in waiting do
			if not of[id].strikes then
				order.strike(id, PREY)
			end
		end
		return
	end
	local aim = if eye then of[eye].striking else nil
	if aim and aim.site and aim.part then
		for _, id in band(all, waits, STRIKERS) do
			order.strike(id, aim.site, aim.part)
		end
	else
		local who, site, part = wall(ask, waiting)
		if who and site and part then
			order.strike(who, site, part)
		end
	end
end

-- Back to the hollow, a few at a time. Whoever cannot go holds where they stand.
-- When all who are sent can go, one of those who hold goes too, once they have a
-- way: nobody is told in vain.
local function home(ask: Ask, order: Order)
	local all = roster(ask)
	local stuck = go(order, band(all, astray, WAVE), HOLLOW)
	if #stuck > 0 then
		order.group(stuck, "hold")
		return
	end
	local one = band(all, held, 1)[1]
	if one and ask.way(one, HOLLOW.x, HOLLOW.z).metres ~= nil then
		go(order, { one }, HOLLOW)
	end
end

local raid: Voice = {
	kinds = { RAIDERS },
	strike = function(event, ask, order)
		if ours(ask, event.person) then
			local calm = band(roster(ask), function(now)
				return not inside(now)
			end)
			for _, id in calm do
				order.strike(id, PREY)
			end
		end
	end,
	tick = function(event, ask, order)
		local look = event.tick % AGAIN
		if event.minute == DAWN then
			home(ask, order)
		elseif look ~= 60 and look ~= 180 then
			return
		elseif calm(event.minute) or beaten(ask) then
			if look == 60 then
				home(ask, order)
			end
		else
			-- Only a blow tells them anything between two looks, which are two
			-- minutes apart or more: whoever was told within the last one was
			-- struck and strikes back, and is left to it at this look.
			local all: { One } = {}
			for _, one in roster(ask) do
				if (one.now.told_at or 0) <= event.time - 1 then
					all[#all + 1] = one
				end
			end
			night(ask, order, event.time - (event.minute - NIGHT) % 1440, all)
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
		end
	end,
	tick = function(event, ask, order)
		local look = event.tick % AGAIN
		if event.minute == DAWN or event.minute == DUSK - LAST then
			for _, house in eating(ask) do
				feed(order, house, if event.minute == DAWN then house.units else 0)
			end
		elseif look == 180 and by_day(event.minute) then
			mend(ask, order, event.tick, event.minute)
		elseif look == 240 and not by_day(event.minute) then
			-- Between the raiders' looks, which take the steps of theirs.
			leave(ask, order, event.tick, event)
		elseif look == 120 then
			-- Right after the raiders' look, or their notice would hide this one. A
			-- look that turns the gate has no steps left for it.
			if not watch(ask, order, event) and not by_day(event.minute) then
				meet(ask, order, event)
			end
		end
		if look == 0 then
			if not by_day(event.minute) then
				stand_to(ask, order, event)
			else
				-- Once: who stood down strikes nobody.
				local back = standing(ask, DEFENDERS, stood_to, CROWD)
				if #back > 0 then
					order.group(back, "stand_down")
				end
			end
		end
	end,
	voices = { raid },
}
