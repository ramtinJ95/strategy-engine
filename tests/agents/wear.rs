use super::*;

fn worn() -> Child {
    Command::new(ENGINE)
        .args(["--wear-fixture", "scenes/wear.json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

const SCENE: &str = include_str!("../../scenes/grade.jsonl");

#[test]
fn wear_never_changes_a_trip() {
    let (map, traffic) = SCENE.trim_end().split_once('\n').unwrap();
    let route = r#"{"op":"route","from":"west","to":"east"}"#;
    let forecast = r#"{"op":"forecast","route":{"between":{"from":"west","to":"east"}},"speed":2,"width":0.6,"height":1.8}"#;
    let step = "{\"op\":\"step\",\"ticks\":1}\n".repeat(600);
    let input =
        format!("{map}\n{route}\n{forecast}\n{traffic}\n{step}{{\"op\":\"fingerprint\"}}\n");
    let clean = transcript(&input, 0);
    let mut child = worn();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert!(out.stdout == clean.as_bytes());
}

#[test]
#[ignore = "wear and cutaway pixel masks; requires a wgpu adapter"]
fn captures_show_wear_only_on_the_named_surface() {
    let map = SCENE.lines().next().unwrap();
    // A quarter pixel of vertical shift puts the road and the grass
    // underneath in the same rows, including at the multisampled edge.
    let camera = json!({"size":[832,832],"yaw":0,"tilt":60,"span":26,"target_y":5.015625});
    let full = json!({"op":"capture","camera":camera});
    let cut = json!({"op":"capture","camera":camera,"cutaway":"pass"});
    // At the east grade the centre pixel is exactly on x=8. The
    // closed rim belongs to pass; only the next pixel is on the bank.
    let rim = json!({"op":"capture","camera":{"size":[129,129],"yaw":0,"tilt":60,
        "span":4.03125,"target":[8,0.5],"target_y":5.02}});
    let input = format!("{map}\n{full}\n{full}\n{cut}\n{rim}\n");
    let clean = run(engine(), &input, true);
    let worn = run(worn(), &input, true);
    let [a, b] = [&clean, &worn].map(|r| decode_png(&r[4], [129, 129]));
    let centre = (129 * 64 + 64) * 4;
    assert_eq!(a[centre..centre + 4], b[centre..centre + 4]);
    assert_ne!(a[centre + 4..centre + 8], b[centre + 4..centre + 8]);
    assert!(worn[1]["png_base64"] == worn[2]["png_base64"]);
    for i in 1..=3 {
        let stats = &worn[i]["stats"];
        assert_eq!(
            stats["last_upload"]["wear_bytes"],
            if i == 1 { 4896 } else { 0 }
        );
        assert_eq!(stats["dynamic_upload_bytes"], 2 * 240);
        assert_eq!(
            stats["estimated_renderer_bytes"].as_u64().unwrap(),
            clean[i]["stats"]["estimated_renderer_bytes"]
                .as_u64()
                .unwrap()
                + 4896
        );
    }
    // Orthographic projection by hand: 32 px/m, south points down.
    // The path and grass heights round to the same rows at this stop.
    let cells = [
        (-9., 0., 5.02),
        (8., 0., 5.02),
        (0., 0., 5.02),
        (3., 3., 5.),
        (0., -11., 0.012),
        (0., 0., 0.02),
    ];
    for i in [1, 3] {
        let [a, b] = [&clean, &worn].map(|r| decode_png(&r[i], [832, 832]));
        let mut sums = [(0i64, 0); 6];
        let pixels = a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0);
        for (k, (p, q)) in pixels.enumerate() {
            let x = (k % 832) as f64 + 0.5;
            let y = (k / 832) as f64 + 0.5;
            let mask = cells.iter().position(|&(u, v, h)| {
                let left = 416. + 32. * u;
                let top = 416. + 16. * (5.015625 - h);
                let row = 32. * 60f64.to_radians().sin();
                (left..left + 32.).contains(&x)
                    && (top + row * v..top + row * (v + 1.)).contains(&y)
            });
            if let Some(m) = mask {
                sums[m].0 += (0..3)
                    .map(|c| i64::from(p[c]) - i64::from(q[c]))
                    .sum::<i64>();
                sums[m].1 += 3;
            }
            if mask.is_none() || mask == Some(5) || (i == 3 && mask == Some(2)) {
                assert_eq!(p, q, "frame {i} pixel {x},{y}, mask {mask:?}");
            }
        }
        let delta = sums.map(|(sum, n)| {
            assert!(n > 2500);
            sum as f64 / n as f64
        });
        eprintln!("frame {i} mean RGB drops {delta:?}");
        assert!(delta[0] > delta[1] + 15. && delta[1] > 4.);
        assert!(i == 3 || delta[2] > 15.);
        assert!(delta[3] > 8. && delta[4] > 35.);
        assert_eq!(delta[5], 0.);
    }
}
