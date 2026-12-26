--!strict
-- Whoever carries the mark levy leaves work at dusk and goes to the gate, by
-- one order to all of them. At dawn everyone a rule called stands down. The
-- player puts the mark on and takes it off on the cards, at any hour: the
-- rule remembers nothing, it reads the marks. With nobody marked nobody is
-- called. Whoever had their last order from the player is left alone.
local MARK = "levy"
-- Civil minutes.
local DAWN, DUSK = 360, 1080
local GATE = { x = 134, z = -31 }

local function by_day(minute: number): boolean
	return minute >= DAWN and minute < DUSK
end

-- Those who carry the mark and are still at work.
local function marked(ask: Ask): { string }
	local names = {}
	for _, id in ask.marked(MARK) do
		local now = ask.person(id)
		-- Between deliveries they are at home and have no work to leave.
		if not now.fallen and not now.off and now.doing ~= "home" and now.told_by ~= "player" then
			names[#names + 1] = id
		end
	end
	return names
end

-- Those a rule took off the job, mark or no mark.
local function called(ask: Ask): { string }
	local names = {}
	for _, one in ask.people() do
		local now = ask.person(one.id)
		if now.off and not now.fallen and now.told_by and now.told_by ~= "player" then
			names[#names + 1] = one.id
		end
	end
	return names
end

-- One order to all of them, or to the others if some have no way.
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
