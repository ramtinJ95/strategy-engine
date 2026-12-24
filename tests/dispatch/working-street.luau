--!strict
-- Every free carrier of a crew takes a unit, as the built-in rule has it.
return {
	version = 2,
	load = function(job)
		local units = if job.free < job.unclaimed then job.free else job.unclaimed
		return if units < job.capacity then units else job.capacity
	end,
}
