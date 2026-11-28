TAKE Math

CREATE GrassField[
    EDIT INTEGER Rows: 8
    EDIT INTEGER Columns: 8
    EDIT FLOAT Spacing: 0.8
    EDIT FLOAT Length: 1.0

    VOID CREATE Init()[
        GRAB Z IN RANGE(Rows)[
            GRAB X IN RANGE(Columns)[
                FLOAT JitterX: Math.Sin(X * 13.1 + Z * 7.7) * Spacing * 0.18
                FLOAT JitterZ: Math.Sin(X * 3.7 + Z * 11.3) * Spacing * 0.18
                FLOAT Px: (X - (Columns - 1) * 0.5) * Spacing + JitterX
                FLOAT Pz: (Z - (Rows - 1) * 0.5) * Spacing + JitterZ
                FLOAT Yaw: Math.Sin(X * 7.1 + Z * 9.3) * 60
                FLOAT Size: 0.85 + (Math.Sin(X * 2.7 + Z * 4.1) + 1) * 0.15
                INVOKE("circuits/kit.shader/grass/GrassClump.kfab", VECTOR(Px, 0, Pz), VECTOR(0, Yaw, 0), VECTOR(Size, Size * Length, Size))
            ]
        ]
    ]
]
