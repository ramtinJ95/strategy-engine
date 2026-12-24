--!strict
-- One part of the palisade is put up again whenever it is broken, and one gate
-- is shut while news of people of this kind is young.
-- A script remembers nothing from one call to the next, but the orders are on
-- record. What the player did stays: work they called off is not ordered again
-- until another blow breaks the part, a gate that they shut is not opened, and
-- one that they open again is left open until there is other news.
local SITE, PART = "watch2-b3", "stakes"
-- The gate in the first wall that the player builds, by a leaf of it. Without
-- one there is nothing to shut, and with a leaf down it cannot be.
local GATE, LEAF = "wall1-gate1", "leaf_a"
local KIND = "stranger"
-- Civil minutes: how long news is young, and how long the gate is tried again
-- after it came, for somebody may stand in it.
local STALE, TRIES = 120, 30

-- The newest sighting of that kind that is not too old, if any is and there is
-- a gate to shut.
local function young(ask: Ask): Sighting?
	if not ask.part(GATE, LEAF) then
		return nil
	end
	for _, seen in ask.sightings() do
		if seen.kind == KIND and seen.age <= STALE and not seen.gone then
			return seen
		end
	end
	return nil
end

local function shut(ask: Ask): Shut?
	for _, one in ask.shut() do
		if one.id == GATE then
			return one
		end
	end
	return nil
end

-- Order the part up again if it is broken and nobody has. If the last work on it
-- was called off, only a blow counts.
local function mend(ask: Ask, order: Order, blow: boolean)
	local off = false
	for _, work in ask.works() do
		if work.site == SITE and work.part == PART then
			off = work.phase == "cancelled"
		end
	end
	for _, one in ask.broken() do
		local free = one.order == nil and (blow or not off)
		if one.site == SITE and one.part == PART and free then
			order.repair(SITE, PART)
		end
	end
end

return {
	version = 1,
	every = 60,
	strike = function(event, ask, order)
		if event.site == SITE and event.part == PART and event.outcome == "breaks" then
			mend(ask, order, true)
		end
	end,
	sighting = function(event, ask, order)
		if young(ask) and not shut(ask) then
			order.gate(GATE, false)
		end
	end,
	tick = function(event, ask, order)
		local news, now = young(ask), shut(ask)
		-- One order at a time: if it is refused, so is all else on this tick.
		if news and news.told and not now and event.time - news.told <= TRIES then
			order.gate(GATE, false)
		elseif not news and now and now.told_by ~= "player" then
			order.gate(GATE, true)
		else
			mend(ask, order, false)
		end
	end,
}
