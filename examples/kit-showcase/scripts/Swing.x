# Swings a limb back and forth around its local X axis (walk cycle).
TAKE Transform, Time, Math

CREATE Swing[
    EDIT FLOAT Amplitude: 35.0
    EDIT FLOAT Rate: 5.0
    EDIT FLOAT Phase: 0.0

    VOID CREATE Update(FLOAT dt)[
        Transform.Rotation: VECTOR(Math.Sin(Time.Elapsed * Rate + Phase) * Amplitude, 0, 0)
    ]
]
