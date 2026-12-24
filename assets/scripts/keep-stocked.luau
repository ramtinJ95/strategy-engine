--!strict
-- A site that is down to its last unit when a load comes in gets one more.
-- Work has all that it needs on order already, and is left alone.
-- A script remembers nothing from one call to the next: it goes by what it
-- is told and what it asks.
return {
	version = 1,
	arrival = function(event, ask, order)
		if event.serves ~= "work" and ask.stock(event.site, event.good) < 2 then
			order.reorder(event.request, 1)
		end
	end,
}
