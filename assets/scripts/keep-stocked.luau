--!strict
-- A site that is down to its last unit when a load comes in gets one more.
-- A script remembers nothing from one call to the next: it goes by what it
-- is told and what it asks.
return {
	version = 2,
	arrival = function(event, ask, order)
		if ask.stock(event.site, event.good) < 2 then
			order.reorder(event.request, 1)
		end
	end,
}
