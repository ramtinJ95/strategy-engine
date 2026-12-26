import json, pathlib, re, subprocess
root = pathlib.Path.home()/'hands-on-quiet26'
receipt = {}
for scene, crop in [('opening-01','1160x602+0+66'),('narrow-01','790x406+0+66')]:
    values = {}
    for version in ['base','after','fix']:
        path = root/version/(scene+'.png')
        value = subprocess.check_output(['magick',str(path),'-crop',crop,'+repage','-alpha','on','-transparent','#1B2427','-transparent','#222928','-alpha','extract','-format','%[fx:(1-mean)*w*h]','info:']).decode()
        n = round(float(value))
        values[version] = n
    receipt[scene] = {'opaque_ink_pixels': values, 'fixed_vs_base_percent': 100*(values['fix']/values['base']-1), 'fixed_vs_first_head_percent': 100*(values['fix']/values['after']-1)}
(root/'fix/ink.json').write_text(json.dumps(receipt,indent=2)+'\n')
print(json.dumps(receipt,indent=2))
