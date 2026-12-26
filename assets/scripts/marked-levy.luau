--!strict
-- Whoever carries the mark levy goes to the gate at dusk, by one order to all
-- of them, with work or without. Each is told once. At dawn everyone a rule
-- called stands down. The player puts the mark on and takes it off on the
-- cards, at any hour: the rule remembers nothing, it reads the marks and the
-- groups. With nobody marked nobody is called. Whom the player holds under an
-- order now is left alone; whom the player has let go may be called.
local MARK = "levy"
-- Civil minutes.
local DAWN, DUSK = 360, 1080
local GATE = { x = 134, z = -31 }

local function by_day(minute: number): boolean
	return minute >= DAWN and minute < DUSK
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

-- Those who carry the mark and are of no group yet. Whoever has a load
-- brings it first, and is called at the next look.
local function marked(ask: Ask): { string }
	local names = {}
	for _, id in ask.marked(MARK) do
		local now = ask.person(id)
		if not now.fallen and now.group == nil and now.doing ~= "carrying" and not held_by_player(now) then
			names[#names + 1] = id
		end
	end
	return names
end

-- Those whom a rule called to a group, mark or no mark.
local function called(ask: Ask): { string }
	local names = {}
	for _, one in ask.people() do
		local now = ask.person(one.id)
		if now.group ~= nil and not now.fallen and now.told_by ~= nil and now.told_by ~= "player" then
			names[#names + 1] = one.id
		end
	end
	return names
end

-- One order to all of them, or to the others if some cannot follow it.
local function muster(order: Order, names: { string })
	local kept: { [string]: boolean } = {}
	for _, one in order.group(names, "go", GATE.x, GATE.z) do
		kept[one.person] = true
	end
	local rest = {}
	for _, id in names do
		if not kept[id] then
			rest[#rest + 1] = id
		end
	end
	if #rest > 0 and #rest < #names then
		order.group(rest, "go", GATE.x, GATE.z)
	end
end

return {
	version = 2,
	every = 60,
	tick = function(event, ask, order)
		local names = if by_day(event.minute) then called(ask) else marked(ask)
		if #names == 0 then
			return
		elseif by_day(event.minute) then
			order.group(names, "stand_down")
		else
			muster(order, names)
		end
	end,
}
