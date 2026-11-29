# Sweeps a spotlight left and right.
TAKE Transform, Time, Math

CREATE SpotSweep[
    EDIT FLOAT Pitch: -55.0
    EDIT FLOAT Yaw: 0.0
    EDIT FLOAT Range: 35.0

    VOID CREATE Update(FLOAT dt)[
        Transform.Rotation: VECTOR(Pitch, Yaw + Math.Sin(Time.Elapsed * 0.7) * Range, 0)
    ]
]
