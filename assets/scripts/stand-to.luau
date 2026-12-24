--!strict
-- When somebody tells of people of this kind, the guards leave their work and
-- walk to their posts at the gate. They go back once the newest sighting of
-- that kind is too old, or its place was seen empty since.
-- A script remembers nothing from one call to the next: the guards who are on
-- watch are those who are off the job.
local KIND = "stranger"
local POSTS: { [string]: { x: number, z: number } } = {
	["plot4.1"] = { x = 131, z = -27 },
	["plot4.2"] = { x = 137, z = -27 },
}
-- Civil minutes.
local STALE = 120

return {
	version = 1,
	every = 300,
	sighting = function(event, ask, order)
		local news = false
		for _, seen in event.people do
			news = news or seen.kind == KIND
		end
		if not news then
			return
		end
		for _, one in ask.people() do
			local post = POSTS[one.id]
			if post and not ask.person(one.id).off then
				order.duty(one.id, false)
				order.send(one.id, post.x, post.z)
			end
		end
	end,
	tick = function(event, ask, order)
		for _, seen in ask.sightings() do
			if seen.kind == KIND and seen.age <= STALE and not seen.gone then
				return
			end
		end
		for _, one in ask.people() do
			if POSTS[one.id] and ask.person(one.id).off then
				order.duty(one.id, true)
			end
		end
	end,
}
