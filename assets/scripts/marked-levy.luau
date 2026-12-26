--!strict
-- Whoever carries the mark levy goes to the gate at dusk, a wave at a time,
-- with work or without. Each is told once. At dawn everyone a rule called
-- stands down. The player puts the mark on and takes it off on the cards, at
-- any hour: the rule remembers nothing, it reads the marks and the groups.
-- With nobody marked nobody is called. Whom the player holds under an order
-- now is left alone; whom the player has let go may be called.
local MARK = "levy"
-- Civil minutes.
local DAWN, DUSK = 360, 1080
-- Where they stand by the gate, ROOM to each, one spot after another.
local ROOM = 6
local SPOTS = {
	{ x = 134, z = -31 },
	{ x = 128, z = -31 },
	{ x = 134, z = -25 },
	{ x = 128, z = -25 },
	{ x = 122, z = -31 },
}
-- A tick has steps for few ways and some looks. A group of WAVE is ordered
-- twice at most, after a look at LOOKS people at most. The others are next,
-- at the next look, which starts further along.
local WAVE, LOOKS = 6, 32

local function by_day(minute: number): boolean
	return minute >= DAWN and minute < DUSK
end

-- Those to look at now: LOOKS at most, from a place that moves on with the
-- minute, so that a long list is gone through over a few looks.
local function some(ids: { string }, minute: number): { string }
	local n = #ids
	local from = if n > 0 then minute % n else 0
	local out = {}
	for i = 1, if n < LOOKS then n else LOOKS do
		out[i] = ids[(from + i - 1) % n + 1]
	end
	return out
end

-- The player told them last, and they still follow it: off the job, or sent
-- somewhere and on their way or waiting there.
local function held_by_player(now: Whereabouts): boolean
	if now.told_by ~= "player" then
		return false
	end
	local doing = now.doing
	return now.off == true
		or now.to ~= nil
		or doing == "walking"
		or doing == "waiting"
		or doing == "stopped"
end

-- A wave of those who carry the mark and are of no group yet, and how many
-- of the others a rule called. Whoever has a load brings it first, and is
-- called at a later look.
local function marked(ask: Ask, minute: number): ({ string }, number)
	local names, taken = {}, 0
	for _, id in some(ask.marked(MARK), minute) do
		local now = ask.person(id)
		if now.group ~= nil then
			if now.told_by ~= "player" then
				taken += 1
			end
		elseif #names < WAVE and not now.fallen and now.doing ~= "carrying" and not held_by_player(now) then
			names[#names + 1] = id
		end
	end
	return names, taken
end

-- A wave of those whom a rule called to a group, mark or no mark.
local function called(ask: Ask, minute: number): { string }
	local ids = {}
	for _, one in ask.people() do
		ids[#ids + 1] = one.id
	end
	local names = {}
	for _, id in some(ids, minute) do
		local now = ask.person(id)
		if now.group ~= nil and not now.fallen and now.told_by ~= nil and now.told_by ~= "player" then
			names[#names + 1] = id
			if #names == WAVE then
				break
			end
		end
	end
	return names
end

-- Those of them who are not among those who cannot.
local function without(names: { string }, cannot: { Cannot }): { string }
	local kept: { [string]: boolean } = {}
	for _, one in cannot do
		kept[one.person] = true
	end
	local rest = {}
	for _, id in names do
		if not kept[id] then
			rest[#rest + 1] = id
		end
	end
	return rest
end

-- At dawn: one order to all of them, or to the others if some cannot.
local function stand_down(order: Order, names: { string })
	if #names == 0 then
		return
	end
	local rest = without(names, order.group(names, "stand_down"))
	if #rest > 0 and #rest < #names then
		order.group(rest, "stand_down")
	end
end

-- At dusk: one order to as many as there is room for at the spot that the
-- called before them have not filled, or to the others if some cannot. If
-- none of them fits there, all to the spot after.
local function muster(order: Order, wave: { string }, taken: number)
	local room = ROOM - taken % ROOM
	local names = {}
	for i = 1, if #wave < room then #wave else room do
		names[i] = wave[i]
	end
	if #names == 0 then
		return
	end
	local at = taken // ROOM
	local spot = SPOTS[at % #SPOTS + 1]
	local rest = without(names, order.group(names, "go", spot.x, spot.z))
	if #rest == 0 then
		rest, spot = names, SPOTS[(at + 1) % #SPOTS + 1]
	elseif #rest == #names then
		return
	end
	order.group(rest, "go", spot.x, spot.z)
end

return {
	version = 2,
	every = 60,
	tick = function(event, ask, order)
		if by_day(event.minute) then
			stand_down(order, called(ask, event.minute))
		else
			local wave, taken = marked(ask, event.minute)
			muster(order, wave, taken)
		end
	end,
}
