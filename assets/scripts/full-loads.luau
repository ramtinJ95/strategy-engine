--!strict
if free <= unclaimed and free <= capacity then return free end
if capacity < unclaimed then return capacity end
return unclaimed
