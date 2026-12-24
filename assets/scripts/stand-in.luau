--!strict
-- Whenever a place at a job is nobody's, somebody of the valley who has no work
-- gets it: at once when a blow fells whoever had it, and also when it stood
-- empty before. A place that makes something goes before a carrier's.
-- Whoever is off the job keeps their place: they may come back to it.

-- Ticks between two looks.
local AGAIN = 300

-- The first place that wants a hand.
local function empty(ask: Ask): Place?
	local seat: Place? = nil
	for _, place in ask.places() do
		if place.free then
			if place.makes then
				return place
			end
			seat = seat or place
		end
	end
	return seat
end

-- One at a time: the next look finds the next. Whoever is not at home without
-- work builds something or is out on an order, and is left to it.
local function fill(ask: Ask, order: Order)
	local place = empty(ask)
	if not place then
		return
	end
	for _, one in ask.people() do
		local able = if place.makes then one.can_work else one.can_carry
		if able and one.home and not one.work and not one.fallen then
			if ask.person(one.id).doing == "home" then
				order.employ(one.id, place.site, place.makes)
				return
			end
		end
	end
end

return {
	version = 1,
	every = AGAIN,
	strike = function(event, ask, order)
		if event.outcome == "falls" then
			fill(ask, order)
		end
	end,
	tick = function(event, ask, order)
		fill(ask, order)
	end,
}
