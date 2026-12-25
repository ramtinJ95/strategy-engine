--!strict
-- This speaks for people of one kind: it knows where each of them is, and
-- nothing of anybody else. They strike one part of a wall until it is down,
-- and then go through the breach together: at once when a blow breaks it, or
-- else when the script next looks. So it also goes on after a load, and with a
-- part that comes down later because somebody was under it.
-- Whoever had an order before keeps it until then, and whoever had their last
-- one from the player is left alone.
local KIND = "stranger"
local SITE, PART = "watch2-b3", "stakes"
local BEYOND = { x = 125, z = 30 }
-- So near to it they are there, in metres.
local THERE = 8
-- A tick has steps for few orders to strike, and for a group of this many to
-- be ordered once more without those who cannot follow. The others are next.
local STRIKERS, WAVE = 4, 8
-- Ticks between two tries to send those through who are still on this side.
-- Looking for a way that is not there is what takes the longest.
local AGAIN = 300

local function strike(ask: Ask, order: Order)
	local given = 0
	for _, one in ask.people() do
		if not one.fallen and given < STRIKERS then
			if ask.person(one.id).told_by == nil then
				order.strike(one.id, SITE, PART)
				given += 1
			end
		end
	end
end

-- Those on their way are sent again only if they went there to strike.
local function pass(ask: Ask, order: Order, broke: boolean)
	local names = {}
	for _, one in ask.people() do
		if not one.fallen and #names < WAVE then
			local now = ask.person(one.id)
			local x, z = now.x - BEYOND.x, now.z - BEYOND.z
			local far = x * x + z * z > THERE * THERE
			if far and now.told_by ~= "player" and (broke or now.doing ~= "walking") then
				names[#names + 1] = one.id
			end
		end
	end
	if #names == 0 then
		return
	end
	local kept: { [string]: boolean } = {}
	for _, one in order.group(names, "go", BEYOND.x, BEYOND.z) do
		kept[one.person] = true
	end
	local rest = {}
	for _, id in names do
		if not kept[id] then
			rest[#rest + 1] = id
		end
	end
	if #rest > 0 and #rest < #names then
		order.group(rest, "go", BEYOND.x, BEYOND.z)
	end
end

return {
	version = 2,
	every = 60,
	voices = {
		{
			kinds = { KIND },
			strike = function(event, ask, order)
				if event.site == SITE and event.part == PART and event.outcome == "breaks" then
					pass(ask, order, true)
				end
			end,
			tick = function(event, ask, order)
				if ask.part(SITE, PART) then
					strike(ask, order)
				elseif event.tick % AGAIN == 0 then
					pass(ask, order, false)
				end
			end,
		},
	},
}
