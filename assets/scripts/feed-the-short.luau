--!strict
-- A site that goes without what it uses up gets that much ordered, unless
-- enough is on its way already.
return {
	version = 2,
	unmet_need = function(event, ask, order)
		local request = event.request
		if request and event.coming < event.units then
			order.reorder(request, event.units - event.coming)
		end
	end,
}
